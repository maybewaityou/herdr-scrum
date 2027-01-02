# 更新与退回

[← README](../README.zh-CN.md) · [English](updating.md) | **简体中文**

## 更新

`herdr plugin update` 更新从 GitHub 安装的插件。每次 `herdr plugin update` 都会装进新目录,装完会让 [CLI 的软链接](../README.zh-CN.md#安装)指向新版本。[后台定时任务](facilitator-and-notifications.zh-CN.md#后台定时任务)和[实时连接](facilitator-and-notifications.zh-CN.md#实时连接)也会跟着更新。每个版本都由 Herdr 从源码构建,没有跳过构建的选项。

想确认更新是否生效,运行 `herdr-scrum --version`。它会显示构建时的提交,例如 `herdr-scrum 0.6.0 (6f2e672)`;`doctor` 的第一行也是它。Herdr 安装的是哪个提交,可以用 `herdr plugin list` 查看。源码不带 Git 信息时只显示版本号;调试版本显示 `(debug)`,不显示提交。

更新插件不会重启已经打开的看板,它会继续运行旧版本。更新后看板下一次刷新时,状态行下方的边框会提示有新版本:确认没有写到一半的内容后,按 `q` 退出,再重新打开看板。只按快捷键的话,移过来的还是旧版本。0.3.0 及更早的看板不会提示。

如果新版本修改了数据库(0.6.0 就是这样),更新前先关闭所有看板,并停掉所有 `herdr-scrum sync --watch`,因为旧版本未必能使用新的数据库。

## 退回旧版本

新版本可能会修改数据库的 schema,而旧版本未必能使用改过的数据库。因此新版本的第一条命令会先备份数据库,再升级它。如果备份失败(例如磁盘已满),数据库保持原样,命令会说明原因。

备份是完整的 SQLite 文件,和 `scrum.db` 一起放在状态目录里(`herdr-scrum doctor` 会打印路径)。`scrum-v80-20270102-153000.db` 的 schema 是 v80,备份于 UTC 时间 2027-01-02 15:30:00。只保留最近 3 份;想长期保留某一份,把它改名即可。哪个版本引入了哪个 schema,见 [CHANGELOG](../CHANGELOG.md)。

以退回 0.5.0(schema v80)为例:

1. 关闭看板,停掉所有 `herdr-scrum sync --watch`,并运行 `herdr-scrum watch uninstall`,否则后台定时任务会在一分钟内把数据库再升级一次。完成之前不要让 Agent 使用看板。
2. 先安装旧版本,否则新版本会把备份再升级一次:

   ```bash
   herdr plugin install maybewaityou/herdr-scrum --ref v0.5.0 --yes
   ```

3. 用备份替换数据库。`scrum.db-wal` 和 `scrum.db-shm` 属于升级后的数据库,必须一起移走。命令只移动 `scrum.db`、`scrum.db-wal` 和 `scrum.db-shm`,后两个只在存在时移动,所以改名成 `scrum.db.bak` 这类以 `scrum.db` 开头的备份保持原样。把第二行改成你的备份的文件名,再把所有行作为一条命令运行。哪一行失败就停在哪一行,所以只有升级后的数据库已经移走,才会复制备份:

   ```bash
   cd ~/.local/state/herdr/plugins/maybewaityou.scrum &&
     backup=scrum-v80-20270102-153000.db &&
     ls "$backup" &&
     upgraded=$(mktemp -d upgraded-XXXXXX) &&
     { [ ! -e scrum.db-wal ] || mv scrum.db-wal "$upgraded/"; } &&
     { [ ! -e scrum.db-shm ] || mv scrum.db-shm "$upgraded/"; } &&
     mv scrum.db "$upgraded/" &&
     cp "$backup" scrum.db
   ```

   如果它在第一个 `mv` 之前就停下,例如备份不存在或 `mktemp` 失败,那么什么也没有移动:排除原因后再运行一次即可。如果它停在某个 `mv` 或 `cp`,先不要再运行:下一次会另建一个 `upgraded-*` 目录,失败的那次已经移走的文件就会分在两处。运行下面几行,把最新的 `upgraded-*` 目录(也就是失败的那次新建的目录)里的文件移回来,再运行上面的命令。失败的 `cp` 留下的 `scrum.db` 会先被删掉,因为原来的文件在那个目录里。如果目录是空的,这几行只会删掉它:

   ```bash
   cd ~/.local/state/herdr/plugins/maybewaityou.scrum &&
     upgraded=$(ls -dt upgraded-* | head -1) &&
     [ -n "$upgraded" ] &&
     { [ ! -e "$upgraded/scrum.db" ] || rm -f scrum.db; } &&
     { rmdir "$upgraded" 2>/dev/null || { mv "$upgraded"/* . && rmdir "$upgraded"; }; }
   ```

4. 从 [`config.toml`](configuration.zh-CN.md) 里删掉旧版本不认识的设置。只要还有一项,每条命令都会警告并指出是哪一项,而且整个文件都不生效。0.5.0 不认识 `[machines.<name>]` 里的 `may_change`,也不认识 `[agent_tests]`。请在打开看板或运行 `herdr-scrum watch install` 之前做这一步:文件改好之前,0.5.0 会[暂停自动运行而又取决于设置的步骤](configuration.zh-CN.md#配置文件),其余的按内置的默认设置运行;0.4.0 及更早的版本不会等文件改好,后台也按内置的默认设置继续。

升级之后的改动只保存在新建的目录里,例如 `upgraded-k3Xw9q`。每运行一次这条命令,都会另建一个目录,不动以前的。不再需要里面的内容时,再删除它们。

## 卸载

卸载插件之前,先用 `herdr-scrum watch uninstall` 移除[后台定时任务](facilitator-and-notifications.zh-CN.md#后台定时任务)。这台电脑连接了[同步服务](machines.zh-CN.md#移除机器)时,再运行 `herdr-scrum hub disconnect`。
