# agent-cargo

[English](README.md) · [下载](https://github.com/Alonoril/ai-agent-cargo/releases) · [MIT 许可](LICENSE)

默认在 Mac 上让两个 Agent 同时编译 Rust。第三个任务等待任一槽位释放，项目之间复用构建缓存。手动终端和 rust-analyzer 保持原有配置。

## 安装

适用于 Apple Silicon 和 Intel。请在 Mac 的终端执行以下命令。安装程序会下载最新发布版，用同一发布中的 SHA256 清单验证文件，无需 sudo。执行前请确认你信任该仓库，可先查看[安装脚本](scripts/install.sh)。

```sh
curl -fsSL https://raw.githubusercontent.com/Alonoril/ai-agent-cargo/main/scripts/install.sh | bash
export PATH="$HOME/.local/bin:$PATH"
agent-cargo doctor
```

如果新终端找不到命令，请把 export 那一行加入 Shell 启动配置。构建需要 rustup 提供的 `~/.cargo/bin/cargo`。使用 RTK 的规则和示例还需要安装 rtk。安装脚本不会代装 Rust 或 RTK。

```sh
agent-cargo run codex rtk cargo check
agent-cargo run gemini rtk cargo test
agent-cargo run antigravity rtk cargo clippy
agent-cargo run claude cargo build
agent-cargo status --sizes
```

## 管理等待队列

要启用即时调度，在本机配置的 `[pool]` 中设置 `scheduling = "immediate"` 和 `jobs_per_agent = 20`。有可用槽位就启动构建，槽位全忙时立即报错。启动前采样 150 毫秒，按空闲逻辑核估算默认 jobs，最低为 1，上限为 `jobs_per_agent`。显式传入 Cargo 的 `--jobs` 仍然有效。两种模式都遵循磁盘保护和槽位锁。`status` 会显示当前模式和磁盘允许使用的槽位数。

默认 `scheduling = "queued"`，按入队顺序调度，支持手动指定优先级。

升级时先等旧二进制的排队任务结束，再启用即时调度，以免旧进程无法读取配置。当前版本中已排队的任务会保留排位，新来的即时请求可以先取得空闲槽。

用 `agent-cargo status` 查看等待中的 PID。例如，若目标行显示 `Waiting ... pid=12345`，执行 `agent-cargo prioritize 12345`。标有 `PRIORITY` 的任务优先获得下一个可用槽，不会打断正在编译的任务。再次指定另一个 PID 会替换之前的选择，执行 `agent-cargo prioritize --clear` 可取消。任务获槽或退出后优先权自动失效，其余任务按入队顺序运行。

等待中的新版进程会重新读取配置。增加 `slots` 后，已排队的请求可使用新增槽位及最新的 `jobs_per_agent`。缩减槽数不会终止在途构建。保存期间配置无效时，已排队的请求会等待配置恢复。磁盘保护仍然生效。

升级前已在等待的旧版进程标为 `LEGACY`。这些进程保留启动时的配置，独立竞争原有槽位，不参与新版排序，无法用 `prioritize` 提权。让它们自然结束即可。

## 运行与维护

- 入口在 `~/.local/bin`。只有 run 启动的命令才会使用受管 Cargo。直接使用绝对路径或重置 PATH 会绕过调度。
- 首次安装和 `agent-cargo setup` 会先备份已有的 `~/.codex/AGENTS.md`、`~/.gemini/GEMINI.md`（与 Antigravity 共享）和 `~/.claude/CLAUDE.md`，再写入带标记的规则。规则允许工具缺失时从本仓库自动安装。更新后请开启新会话。新增 Agent 后可以再次执行 setup。
- 在 `~/.local/share/agent-cargo/config.toml` 修改[默认配置](config.toml)。默认两个槽位，每个槽位使用 8 个 Cargo 编译任务。主槽位复用 `~/.rust_target`。工具探测原生 debug 和 release 锁，其他进程仍可能在探测后抢占。请勿把个人文件放进备用槽位。
- 前台命令退出时清理 `~/agents-tmp/<agent>/` 下的本次任务目录，交付文件请提前移出。后续运行回收超过 24 小时且未被占用的受管临时目录，以及闲置 7 天的备用缓存。空间低于 60 GiB 时回收空闲备用缓存，若仍低于阈值则只使用主槽位。低于 30 GiB 时暂停新构建。主缓存始终保留。
- 每 24 小时最多检查一次新版本，断网可继续使用。执行 `agent-cargo update` 更新，执行 `agent-cargo --version` 查看版本。`agent-cargo uninstall` 删除已安装的命令、Cargo 包装入口和受管规则，保留配置、备份和缓存。
