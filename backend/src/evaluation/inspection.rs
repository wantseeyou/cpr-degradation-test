//! 自动巡检的并发与冷却只作用于不同账号之间，不改变单账号的复检排期。
use super::*;
use tokio::{sync::Notify, task::JoinSet, time::Instant};

// CPR 每次维护调用最多同时持有 16 个模型流，手动绘图队列最多占用 6 个。
const MAX_CONCURRENCY: usize = 16 - MAX_CONCURRENT_PELICANS;
const MAX_INTERVAL_SECONDS: u64 = 3600;
pub(super) const IDLE_POLL: Duration = Duration::from_secs(30);
pub(super) static CHANGED: Notify = Notify::const_new();

/// 同一轮派发使用同一份已校验的配置。
pub(super) struct Pace {
    /// 自动巡检同时占用的账号数上限，不包含手动测试。
    limit: usize,
    /// 每一路完成一个账号后到接取下一账号的最短等待时间。
    interval: Duration,
}

impl Pace {
    /// 缺省值由旧配置兼容层补齐，显式传入的非整数或越界值必须报错。
    pub(super) fn parse(config: &Value) -> Result<Self, PluginFault> {
        let limit = config["inspection_concurrency"]
            .as_u64()
            .filter(|v| (1..=MAX_CONCURRENCY as u64).contains(v))
            .ok_or_else(|| fault("巡检并发数必须是 1–10 的整数"))?;
        let seconds = config["inspection_interval_seconds"]
            .as_u64()
            .filter(|v| *v <= MAX_INTERVAL_SECONDS)
            .ok_or_else(|| fault("巡检间隔必须是 0–3600 秒的整数"))?;
        Ok(Self {
            limit: limit as usize,
            interval: Duration::from_secs(seconds),
        })
    }

    /// 运行中的账号先占位，再按最近完成时间扣除冷却中的名额。降并发只停止补位，不打断正在写结果的任务。
    fn capacity(
        &self,
        running: usize,
        finishes: &VecDeque<Instant>,
        now: Instant,
    ) -> (usize, Instant) {
        let mut free = self.limit.saturating_sub(running);
        let mut wake = now + IDLE_POLL;
        for finish in finishes.iter().rev().take(free) {
            let ready = *finish + self.interval;
            if ready <= now {
                break;
            }
            free -= 1;
            wake = wake.min(ready);
        }
        (free, wake)
    }
}

/// CPR 会定期结束并重新调用维护入口。轮转位置和各路的冷却属于进程，不能随调用结束而归零。
struct Rotation {
    /// 下一次扫描的起点，避免长间隔下始终从首个账号开始。
    cursor: usize,
    /// 仅记录闲置名额最后一次完成的时刻，按完成先后排列。
    finishes: VecDeque<Instant>,
}

static ROTATION: Mutex<Rotation> = Mutex::new(Rotation {
    cursor: 0,
    finishes: VecDeque::new(),
});

impl Rotation {
    /// 派发时先复用最早空闲的名额，不能把同一路的多次完成当成多路冷却。
    fn reserve(&mut self, next: usize, remaining: usize) {
        self.cursor = next;
        let used = self.finishes.len().saturating_sub(remaining);
        self.finishes.drain(..used);
    }
}

// 在主循环处理完失败退避之前，完成的任务仍须持有账号锁，防止其他路重取未成功写回的账号。
type Completion = (Guard, Result<(), PluginFault>);

/// 一次宿主维护调用内共享的自动巡检队列，所有检测方式共用容量和账号轮转顺序。
#[derive(Default)]
pub(super) struct Pool {
    /// 已派发而尚未回收的账号任务，取消维护时统一停止。
    pub(super) tasks: JoinSet<Completion>,
    /// 没有待处理账号时共享一次空闲轮询，避免每个完成的任务都重扫账号目录。
    pub(super) idle_until: Option<Instant>,
}

impl Pool {
    /// 完成的名额各自进入冷却；存储失败时退避，避免零间隔反复向同一账号发请求。
    pub(super) fn finished(
        &mut self,
        result: Result<Completion, tokio::task::JoinError>,
    ) -> Instant {
        let now = Instant::now();
        {
            let finishes = &mut ROTATION.lock().unwrap().finishes;
            if finishes.len() == MAX_CONCURRENCY {
                finishes.pop_front();
            }
            finishes.push_back(now);
        }
        match result {
            Ok((_, Ok(()))) => return now,
            Ok((_, Err(e))) => eprintln!("自动巡检保存失败：{:?}", e.code),
            Err(_) => eprintln!("自动巡检任务异常退出"),
        }
        self.idle_until = Some(now + IDLE_POLL);
        now + IDLE_POLL
    }

    /// 一次发现可用账号并填满空闲名额，禁止每路分别扫描完整名单。
    pub(super) async fn refill(
        &mut self,
        host: &HostClient,
        running: &Running,
        alerts: &Alerts,
    ) -> Result<Instant, PluginFault> {
        if let Some(until) = self.idle_until
            && until > Instant::now()
        {
            return Ok(until);
        }
        self.idle_until = None;
        let idle = Instant::now() + IDLE_POLL;
        let Ok(plan) = PLAN_LOCK.try_lock() else {
            return Ok(idle);
        };
        let (version, saved) = get(host, "settings").await?;
        let config = settings(saved);
        if config["enabled"] != true {
            return Ok(idle);
        }
        let pace = validate_settings(&config)?;
        // 恢复中断的排期写入时不启动新检测，直到所有账号使用同一份计划。
        if let Some(v) = version {
            match config[SCHEDULE].as_i64() {
                Some(0) => {}
                None => {
                    repair_legacy(host, v, config).await?;
                    return Ok(Instant::now());
                }
                Some(_) => {
                    apply_plan(host, v, config).await?;
                    return Ok(Instant::now());
                }
            }
        }
        drop(plan);
        let (free, wake) = pace.capacity(
            self.tasks.len(),
            &ROTATION.lock().unwrap().finishes,
            Instant::now(),
        );
        if free == 0
            || !effective_inspection_window(host, &config)
                .await?
                .is_open(now_ms())
        {
            return Ok(wake);
        }

        let kind = match config["inspection_mode"].as_str() {
            Some("tibo") => RunKind::Tibo,
            Some("pelican") => RunKind::Pelican,
            Some("audio") => RunKind::Audio,
            _ => RunKind::Candy,
        };
        let mut list = accounts(host).await?;
        let len = list.len();
        if len == 0 {
            self.idle_until = Some(idle);
            return Ok(idle);
        }
        let mut cursor = ROTATION.lock().unwrap().cursor % len;
        list.rotate_left(cursor);
        let mut candidates = list.into_iter();
        let mut jobs = Vec::with_capacity(free);
        let mut next_due = idle;
        // SDK 只支持按键读取状态。所有路共享一次扫描，只为剩余名额并行预取，不为每个账号启动常驻任务。
        let mut checks = JoinSet::new();
        while jobs.len() < free {
            while jobs.len() + checks.len() < free {
                let Some(account) = candidates.next() else {
                    break;
                };
                cursor = (cursor + 1) % len;
                let id = text(&account, "account_id")?;
                if !in_scope(&config, &account) || running.lock().unwrap().contains_key(id) {
                    continue;
                }
                let key = account_key(id);
                let client = host.clone();
                checks.spawn(async move {
                    let (_, state) = get(&client, &key).await?;
                    let due = state["next_at_ms"].as_i64();
                    Ok::<_, PluginFault>((account, due, state["inspection_enabled"] != false))
                });
            }
            let Some(check) = checks.join_next().await else {
                break;
            };
            let (account, due, enabled) = check
                .map_err(|_| PluginFault::new(ErrorCode::Fault, "巡检排期读取任务异常退出"))??;
            if !enabled {
                continue;
            }
            if let Some(ms) = due.map(|t| t.saturating_sub(now_ms())).filter(|ms| *ms > 0) {
                next_due = next_due.min(Instant::now() + Duration::from_millis(ms as u64));
                continue;
            }
            // 异步读取期间手动测试也可能占用该账号，启动前以共享锁为准。
            let id = text(&account, "account_id")?;
            if let Ok(guard) = acquire(running.clone(), id, kind) {
                jobs.push((account, due, guard));
            }
        }
        if jobs.len() < free {
            self.idle_until = Some(next_due);
        }
        // 扫描期间可能切换分组、调低并发或进入暂停时段，旧批次不得继续派发。
        if jobs.is_empty()
            || get(host, "settings").await?.0 != version
            || !effective_inspection_window(host, &config)
                .await?
                .is_open(now_ms())
        {
            return Ok(next_due);
        }
        ROTATION
            .lock()
            .unwrap()
            .reserve(cursor, pace.limit - self.tasks.len() - jobs.len());
        for (account, due, guard) in jobs {
            let host = host.clone();
            let alerts = alerts.clone();
            let config = config.clone();
            self.tasks.spawn(async move {
                let result = inspect_account(&host, &alerts, &config, &account, due).await;
                (guard, result)
            });
        }
        Ok(if self.idle_until.is_some() {
            next_due
        } else {
            wake
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 旧记录和旧页面保持原节奏；改并发和秒数不能重排已有的分钟级计划。
    #[test]
    fn existing_settings_keep_their_schedule() {
        let mut config = settings(json!({"enabled": true, "client_key_id":"k"}));
        let old = validate_settings(&config).unwrap();
        assert_eq!(old.limit, 1);
        assert_eq!(old.interval, Duration::from_secs(30));

        config[SCHEDULE] = json!(0);
        let mut update = config.clone();
        update["inspection_concurrency"] = json!(4);
        update["inspection_interval_seconds"] = json!(5);
        assert_eq!(plan_anchor(&config, &update, 999), 0);
        assert!(can_finish(&config, &update, &json!({"enabled":true}), true));

        let old_client = updated_settings(&update, &json!({"enabled": true, "client_key_id":"k"}));
        let retained = validate_settings(&old_client).unwrap();
        assert_eq!(retained.limit, 4);
        assert_eq!(retained.interval, Duration::from_secs(5));
    }

    /// 允许无等待和最大并发，拒绝无效值而不是静默退回默认节奏。
    #[test]
    fn validates_both_bounds_in_each_mode() {
        for mode in ["candy", "tibo", "pelican", "audio"] {
            let mut config = settings(json!({"inspection_mode":mode, "client_key_id":"k"}));
            for (limit, seconds) in [(1, 0), (10, 3600)] {
                config["inspection_concurrency"] = json!(limit);
                config["inspection_interval_seconds"] = json!(seconds);
                assert!(validate_settings(&config).is_ok());
            }
            for (field, invalid) in [
                (
                    "inspection_concurrency",
                    vec![json!(0), json!(11), json!(-1)],
                ),
                ("inspection_interval_seconds", vec![json!(-1), json!(3601)]),
            ] {
                for value in
                    invalid
                        .into_iter()
                        .chain([json!(null), json!(false), json!(2.5), json!("3")])
                {
                    let mut bad = config.clone();
                    bad[field] = value;
                    assert!(validate_settings(&bad).is_err(), "{field}={}", bad[field]);
                }
            }
        }
    }

    /// 各路按各自完成时刻开始冷却，慢账号不能阻塞先结束的一路。
    #[test]
    fn each_lane_reopens_on_its_own_deadline() {
        let start = Instant::now();
        let pace = Pace {
            limit: 3,
            interval: Duration::from_secs(8),
        };
        let mut done = VecDeque::new();
        assert_eq!(pace.capacity(0, &done, start).0, 3);
        assert_eq!(pace.capacity(3, &done, start).0, 0);
        done.push_back(start);
        done.push_back(start + Duration::from_secs(3));
        let first = start + Duration::from_secs(8);
        let second = start + Duration::from_secs(11);
        assert_eq!(
            pace.capacity(1, &done, first - Duration::from_millis(1)),
            (0, first)
        );
        assert_eq!(pace.capacity(1, &done, first), (1, second));
        assert_eq!(pace.capacity(2, &done, first), (0, second));
        assert_eq!(pace.capacity(2, &done, second).0, 1);
    }

    /// 动态调低上限先排空超出的任务；调高后可立即使用新名额，零秒不阻塞下一账号。
    #[test]
    fn resizing_observes_inflight_work_and_preserves_cooldown() {
        let now = Instant::now();
        let done = VecDeque::from([now]);
        let mut pace = Pace {
            limit: 1,
            interval: Duration::from_secs(30),
        };
        assert_eq!(pace.capacity(2, &done, now).0, 0);
        assert_eq!(pace.capacity(0, &done, now).0, 0);
        pace.limit = 4;
        assert_eq!(pace.capacity(2, &done, now).0, 1);
        pace.interval = Duration::ZERO;
        assert_eq!(pace.capacity(2, &done, now).0, 2);
        assert_eq!(pace.capacity(4, &done, now).0, 0);
    }

    /// 同一路连续使用十次，扩容后的九个新名额仍应立即可用。
    #[test]
    fn repeated_dispatch_does_not_give_new_lanes_a_cooldown() {
        let now = Instant::now();
        let mut rotation = Rotation {
            cursor: 0,
            finishes: VecDeque::new(),
        };
        for pos in 1..=10 {
            rotation.reserve(pos, 0);
            rotation.finishes.push_back(now);
        }
        let pace = Pace {
            limit: 10,
            interval: Duration::from_secs(3600),
        };
        assert_eq!(pace.capacity(0, &rotation.finishes, now).0, 9);
        assert_eq!(rotation.cursor, 10);
    }

    /// 维护调用轮换时不重置派发位置，保存失败的账号须等主循环退避后才能重新认领。
    #[tokio::test]
    async fn rotation_outlives_tasks_and_failed_work_keeps_its_lock_until_reaped() {
        let running = Running::default();
        let mut pool = Pool::default();
        ROTATION.lock().unwrap().reserve(1, 0);
        let guard = acquire(running.clone(), "a", RunKind::Candy).unwrap();
        pool.tasks
            .spawn(async move { (guard, Err(fault("保存失败"))) });
        let result = pool.tasks.join_next().await.unwrap();
        assert!(acquire(running.clone(), "a", RunKind::Tibo).is_err());
        assert!(pool.finished(result) > Instant::now());
        assert!(pool.idle_until.is_some());
        assert!(acquire(running, "a", RunKind::Tibo).is_ok());
        drop(pool);
        let mut rotation = ROTATION.lock().unwrap();
        assert_eq!(rotation.cursor, 1);
        assert_eq!(rotation.finishes.len(), 1);
        rotation.reserve(0, 0);
    }
}
