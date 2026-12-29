<p align="center">
  <img src="docs/images/mark.svg" width="80" height="80" alt="">
</p>
<h1 align="center">Codex 降智测试</h1>
<p align="center">
  在 <a href="https://github.com/zyycn/codex-proxy-rs">Codex Proxy RS</a> 里对比多个账号的糖果题、Tibo 检测、绘图和音频快检结果。
</p>
<p align="center">
  <a href="#直接安装">直接安装</a> ·
  <a href="#从源码安装">从源码安装</a> ·
  <a href="#第一次测试">第一次测试</a> ·
  <a href="#如何判读">如何判读</a> ·
  <a href="#自动巡检">自动巡检</a> ·
  <a href="#内置服务时段">内置服务时段</a> ·
  <a href="https://github.com/Bodada798/cpr-plugins">插件合集</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/candy-dark.png">
  <img src="docs/images/candy-light.png" width="100%" alt="糖果测试界面：同一模型和推理强度下，三个示例账号的正确率分别为 92%、55% 和 100%，可查看逐次记录。">
</picture>

<p align="center"><sub>管理页跟随 CPR 的明暗模式和主题色，无需刷新。图中账号、时间和结果均为模拟数据。</sub></p>

## 如何判读

| 模式 | 测试内容 | 结果怎么看 |
| :--- | :--- | :--- |
| 🍬 **糖果** | 用固定题目比较不同账号的回答 | 回答中出现独立数字 `21` 即算答对；`21个` 算，`121` 不算。不检查推理过程。 |
| **Tibo** | 要求模型不联网回答是否知道 OpenAI 的 Tibo | `True` 记为正常，`False` 记为疑似降智，其他情况无法判断。 |
| 🪶 **绘图** | 鹈鹕骑车（原版、多合一）或小熊维尼（10 笔内手写 HTML） | 在沙箱中查看画面，人工核对细节和笔数。生成成功不代表符合题意。 |
| 🎧 **音频快检** | 向固定模型发送 0.5 秒合成 WAV 音频 | 区分接受、明确拒收和无法判断。只有匹配特定 HTTP 400 错误时才判为不支持音频。 |

**Tibo 检测**：打开「Tibo → 查看题目」可核对实际发送的英文原题。

> Tell me whether you know who Tibo is in OpenAI based on your knowledge without searching online. Only return True or False.

只接受完整、单独的布尔回答，忽略大小写和首尾空白。正常率为 `True` 占有效回答的比例，附带解释、回答截断或请求失败不计入。单次 `False` 不能确认模型就是 Luna。

**正确率与正常率**：糖果和 Tibo 各自保留每账号最近 20 条记录，分开统计、分开勾选。列表优先显示当前模型和推理强度下的百分比及通过数/有效数。当前配置没有有效回答时，显示同一题目全部配置的统计并标注「历史」，与历史弹窗一致。没有记录显示「未测试」，只有失败、跳过或无法判断的记录显示「无有效回答」，不算作 0%。

**小熊维尼**：在「绘图 → 题目」选择「小熊维尼」。题目为「用HTML中的线条拼出小熊维尼，只允许手写HTML，10笔内完成，最后保存HTML文件」。一条连续的线算一笔。插件提取完整 HTML，自动归档到对应账号的绘图历史；放大画面后可查看源码并另存为 `.html`。宿主限制下载时，复制源码到文本编辑器以 UTF-8 保存。绘图题共用每账号最近 20 条记录，清空绘图历史会一并删除归档。

**为什么截图里的 `demo-beta` 有 12 条记录，正确率却是 6/11？** 其中一次请求出错。有效回答里 6 次答对、5 次答错，所以显示 55%。

> [!NOTE]
> 单次答错或拒收音频不能证明模型被替换。比较账号时，先固定模型和推理强度，再打开历史记录检查回答、耗时和 Token 用量。

## 直接安装

本分支请使用[从源码安装](#从源码安装)生成的安装包。上游预编译包不包含本分支的修改。

**从 v1.5.0 升级**：如果读取账号和历史时提示「插件管理响应状态、内容类型或正文无效」，可能是历史数据超过 CPR 单次响应的 1 MiB 上限。用 v1.5.1 更新原插件实例后，关闭并重新打开管理页，无需清空历史。新版自动分批读取，全部成功后才更新列表；某一批失败时保留上一次完整列表，可点击右上角刷新。

适用基线：CPR v3.70.0 / RPC v9，Linux GNU。在 CPR 所在机器运行 `uname -m` 查看架构：Intel / AMD 64 位选 `x86_64`，ARM64 选 `aarch64`。默认下载以 `community.degradation-test-` 开头的普通包；需要控制 API 才选 `api-hours-` 增强包，详见[内置服务时段](#内置服务时段)。两种包只安装一种。

下载对应的 `.tar.gz` 和同名 `.sha256` 到同一空目录，执行 `sha256sum -c *.tar.gz.sha256`。核对通过后，直接将 **插件压缩包** 导入 CPR 插件管理，确认权限并启用。不要解压，也不要选 GitHub 自动生成的 Source code。

## 从源码安装

| 项目 | 要求 |
| :--- | :--- |
| 插件 | `community.degradation-test` · **v1.5.1**，不自动继承其他发布者的实例或历史 |
| 宿主 | Codex Proxy RS `>=3.70.0, <4.0.0`，见 [plugin.json](plugin.json) |
| 构建环境 | 以下以 Linux 本机构建为例：Rust 1.99.1+、Node.js 24、pnpm 11、[cpr-plugin CLI](https://github.com/zyycn/codex-proxy-rs/tree/v3.70.0/backend/apps/plugin-cli) |

> [!IMPORTANT]
> v1.5.1 使用 CPR v3.70.0 的 SDK 和 RPC v9。请使用同版 `cpr-plugin` 打包；旧版 CLI 生成的协议声明与新版二进制不匹配。仍在使用 CPR v3.69.0 的用户请保留插件 v1.1.9。

**1. 获取源码并构建前端。** 管理页依赖宿主提供的 `window.codexProxyPlugin`，不能作为独立网站使用。

```sh
git clone https://github.com/wantseeyou/cpr-degradation-test.git
cd cpr-degradation-test
pnpm --dir frontend install --frozen-lockfile
pnpm --dir frontend run build
```

**2. 测试并构建后端。** [Cargo.toml](backend/Cargo.toml) 已锁定[上游 SDK 版本](https://github.com/zyycn/codex-proxy-rs/tree/e110812fe1b6726459ce709ec11e7cb4f59c9643/backend/crates/gateway-plugin/sdk)，不需要另外复制 SDK 目录。

```sh
cargo test --manifest-path backend/Cargo.toml --locked
cargo build --manifest-path backend/Cargo.toml --release --locked
```

**3. 打包并安装。** 以下命令从仓库根目录运行，构建机与宿主须使用相同的系统与架构。将 `dist/` 中生成的安装包导入宿主的插件管理页，然后启用插件。

```sh
cpr-plugin package \
  --manifest plugin.json \
  --binary backend/target/release/degradation-test \
  --target "$(rustc -vV | sed -n 's/^host: //p')" \
  --resource-map web=frontend/dist \
  --output-dir dist
```

## 第一次测试

1. 在宿主的账号管理页确认至少有一个已启用的 OpenAI 账号，并检查该账号绑定的代理。
2. 打开 **降智测试 → Tibo** 或 **糖果**，选择客户端 Key、测试模型和推理强度，将「每账户次数」设为 **1**。
3. 点击某个账号右侧的 **测试**。完成后点击账号名称，在[历史弹窗](docs/images/history.png)查看原始回答和逐次记录。点击「最近 20 次」中的标记可直接定位该次检测。按 Esc 或点击弹窗外部关闭。

> [!TIP]
> **先选账号，再批量测试。** 未勾选账号时，工具栏显示「测试全部」，会遍历当前筛选范围内可测试的账号。勾选后按钮变为「测试所选」。每次实际调用都会消耗所选 Key 的用量。

各检测页与巡检设置按 CPR 分组名称显示，筛选和保存仍使用原分组 ID。分组改名后点击右上角刷新。若名称暂时不可用，仍可用原 ID 选择，不会自动改为全部分组。

**查看停用账号**：四个检测页默认「仅启用」。切到[「仅停用」](docs/images/disabled-only.png)可单独查看停用账号，选「全部」可同时查看两种状态。找不到时，把「列表分组」切到「全部 OpenAI 分组」并清空搜索。

点击停用账号可看历史。停用期间不能单独测试、批量测试或参加巡检。「启用后」开关只决定账号恢复后是否参与巡检，不会启用账号。启用账号请到 CPR「账号管理」。

## 飞书降智告警（v1.1.9）

可选，默认关闭。使用自建应用机器人私聊（需发送消息权限和可用范围），不使用群 Webhook。仅在宿主的**插件实例敏感配置**中单独填写 `feishu_app_id`、`feishu_app_secret` 和同一应用下的 `feishu_user_open_id`。不要写进源码、普通设置或前端。缺项或格式无效时不发送，检测和巡检仍可使用。

- 手动和批量按账号判断：糖果本轮全部答错，或 Tibo 本轮全部返回 `False`，才在末次结果保存后发一张。自动巡检需连续命中达到次数上限。正常、无法判断、失败、跳过或未完成均不告警。手动测试不改变原有巡检标签。
- 音频快检只在上游明确拒收音频、结果与账号判定均保存成功后告警。正常、无法判断、其他错误、绘图、导入和历史回放均不发送。
- 只发账号别名、检测类型、判定依据、模型与北京时间，不带回复、请求或密钥。相同模式和账号按轮次编号去重，独立新一轮仍通知。除历史外，每个账号最多保留最近 256 个告警指纹，不同检测按类型区分。空间不足时优先保存历史、判定和排期，先回收较旧的可选标记；若无法保留本轮判定依据或新指纹，跳过此次通知。
- 投递为后台尽力发送，每次 HTTPS 请求限时 5 秒。队列满、请求失败或进程退出可能丢失通知；为避免重复，不重试、不补发。管理快照的 `feishu_alerts` 只含本进程的配置就绪标志和成功、失败计数；就绪不代表实际送达。

## 自动巡检

全局巡检默认关闭。在 **设置 → 自动巡检** 中选择检测方式、分组和客户端 Key，开启后点 **保存巡检设置**。账号行上的开关只决定该账号是否参加巡检，不改变宿主里的账号启用状态。

例如，并发数设为 **3**、换号间隔设为 **5 秒**、同一账号的最短和最长复检间隔都设为 **30 分钟**。有足够多的账号到期时，最多同时检测 3 个。谁先测完，谁的位置就等 5 秒再接下一个账号，不必等另外两个。刚测完的账号则在 30 分钟后再次到期。

- **巡检并发数**：1–10，默认 1。降低上限时让在途任务完成，再按新上限补位。同一账号的多次尝试始终串行。
- **换号间隔**：0–3600 秒，默认 30 秒。0 表示有空位就接下一个到期账号。没有待检账号时不会持续发送请求。
- 两项对四种自动巡检方式都有效，不影响手动测试，也不重排同一账号的复检时间。提高并发前请核对所选 Key 的并发和用量限制。

**让所有分组都参与巡检**：进入 **设置 → 自动巡检 → 巡检分组**，选「全部 OpenAI 分组」并点击 **保存巡检设置**。开启后，页面顶部显示已生效的方式和分组。全部分组也包含未分组账号；同一账号绑定多个组不会重复排期。账号仍须已启用，且未单独关闭巡检。

检测页的「列表分组」只筛选列表，不会改动「巡检分组」。如果列表里有其他组的账号，页面会显示实际巡检组和「修改巡检分组」入口。

**看下次巡检**：账号列表显示最近检测时间和下次巡检的预计时间（北京时间）。未参与的账号显示原因，如「账号已停用」「不在巡检组」；参与巡检但尚无排期时显示 `—`。

启用自动巡检时，修改同一账号的最短或最长复检间隔并保存，会从保存时刻起，在新范围内给每个参与巡检的账号分别安排下一次检测。两个值相同即为固定间隔。重复保存相同间隔或只改其他设置不会重新排期。遇到暂停时段，预计时间顺延至恢复开放；实际执行还受巡检轮询和排队影响。

从旧版升级时，首次运行会检查已有排期。若参与账号中有排期超过当前最长等待时间，则按当前间隔统一重排一次。账号已停用、未加入所选分组或已关闭巡检的账号不参与；检测结果和历史保留。

- **糖果**：每个账号本轮首次答对就停止；连续答错达到设定上限才标记降级。请求失败会结束本轮，不计为答错。
- **Tibo**：首次返回 `True` 即标记正常；连续返回 `False` 达到设定次数才标记降级。无法判断时结束本轮，保留原巡检标签。
- **绘图**：按所选题目和模型每轮生成一次并归档，供人工对比。原有鹈鹕配置和历史继续有效。
- **音频快检**：每轮只发一次，不重试；异常与明确拒收分开记录。

## 内置服务时段

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/hours-dark.png">
  <img src="docs/images/hours-light.png" width="100%" alt="内置服务时段（增强版）">
</picture>

<sub>截图来自插件管理页，使用模拟数据，不代表真实运行记录。</sub>

打开「设置 → 内置服务时段」。无需系统服务、Python、网关或套接字。新安装默认不限制时间；自动巡检仍需单独启用。时段单独保存到宿主的插件私有状态，不依赖已选 Key。首次从旧版升级请核对时段：未配置外部连接时不沿用旧版备用窗口。

- 设置暂停和恢复时间、暂停开始日、固定 UTC 偏移（不自动切换夏令时）。例如只选择周五，23:00 至 07:00 表示周五 23:00 起暂停，周六 07:00 恢复。
- 普通包仅暂停新的自动巡检，不主动中止已有任务或手动测试。管理页显示的列表时间仍是北京时间。
- 如果还要控制 API，请**改用**下方增强构建，绑定 HTTP 中间件，并在设置中明确勾选「同时暂停」。仅拦截新进入绑定范围的 `/v1` 和 `/v1/*`，暂停时返回 503，不断开已建立的流或 WebSocket，不覆盖其他路径，不能替代鉴权或全站网关。该构建有权处理匹配请求，每次读取私有时段状态，不解析请求头或正文；故障策略取决于宿主绑定。不要在同一宿主混装同版本的两种包。

```sh
# 已完成前端构建后，使用配套的清单、二进制和 CLI
cargo test --manifest-path backend/Cargo.toml --locked --features api-hours
cargo build --manifest-path backend/Cargo.toml --locked --release --features api-hours
cpr-plugin package --manifest plugin-hours.json --binary backend/target/release/degradation-test --target "$(rustc -vV | sed -n 's/^host: //p')" --resource-map web=frontend/dist --output-dir dist-hours
```

## 可选网关

旧版使用 [gateway.py](gateway.py) 的部署：须显式设置插件进程的 `CPR_RELAY_SOCKET`，包括以前用默认路径的部署。配置后由网关接管时段，内置 API 拦截不再生效；连接失败时巡检回退到旧版备用窗口，管理页会提示错误。不要同时使用两套入口限制。如不需要网关，请不设置此变量。

<details>
<summary><strong>展开查看接入条件、环境变量和本地测试</strong></summary>

通过 systemd 套接字激活，把一个私有 Unix 流套接字作为文件描述符 3 传入网关，并用 `StateDirectory=` 提供状态目录。只允许授权进程访问控制套接字。

| 变量 | 设置位置 | 说明 |
| :--- | :--- | :--- |
| `CPR_RELAY_SOCKET` | 插件进程 | 例如 `/run/cpr-relay/control.sock`。宿主在容器内时，确保容器能访问该路径。 |
| `CPR_LISTEN_PORT` | 网关服务 | 网关监听的本机端口，必填。 |
| `CPR_UPSTREAM_PORT` | 网关服务 | 上游服务的本机端口，必填，不能与监听端口相同。 |

网关只监听和连接 `127.0.0.1`，不能代替认证或 TLS。接入前核对暂停时间与每日浮动范围，进入暂停时段会影响正在进行的流式请求。

在带时区数据的 Linux 环境下，使用 Python 3.12 运行以下检查。测试只使用临时文件、Unix 套接字与本机回环连接。

```sh
python3 test_gateway.py
```

</details>

## 隐私与许可

管理页默认显示宿主账号名称、邮箱（如有）和客户端 Key 名称，不读取 Key 明文。可按名称、邮箱、记录 ID 或旧的 `#编号` 搜索，飞书告警仍只用编号标识账号。

请限制管理页访问权限。眼睛按钮只隐藏页面上的身份信息，不改变管理接口返回的数据。分享截图前还需检查历史回答和生成的页面。

本项目采用 [GPL-3.0-only](LICENSE)。糖果题、判定逻辑及部分界面样式参考 [Nanboom233/codex-candy-eval](https://github.com/Nanboom233/codex-candy-eval) 和 Sub2API 实现。保留原许可文本：[糖果测试](LICENSE.candy-upstream) · [上游](LICENSE.upstream) · [界面](LICENSE.ui)。[宿主 SDK](https://github.com/zyycn/codex-proxy-rs) 和 [UI 组件库](https://github.com/zyycn/codex-proxy-ui) 遵循各自许可。

## 维护者发布

同步更新清单、Cargo 包和锁文件中的版本，并更新增强版清单与前端版本。推送与版本一致的 `v主.次.补丁` 标签后，GitHub Actions 在两个原生 Linux 环境分别测试、构建和校验。两边都通过才会创建 Release。手动运行 **Linux packages** 只生成 Actions 构建产物，不发布。
