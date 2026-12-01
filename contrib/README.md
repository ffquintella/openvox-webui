# contrib

Optional helpers that are not part of the main package.

## prune-puppet-reports

Deletes old Puppet server report files for the `system-tidy` plugin
(`maintenance:files:puppet_reports`). It runs as the `puppet` user behind a
systemd socket, so the WebUI never touches the report files itself.

| File | Install to |
| --- | --- |
| `prune-puppet-reports` | `/usr/libexec/openvox-webui/` (root:root 0755) |
| `prune-puppet-reports.conf.example` | `/etc/openvox-webui/prune-puppet-reports.conf` (root:root 0644) |
| `systemd/openvox-webui-prune-puppet-reports.socket` | `/usr/lib/systemd/system/` |
| `systemd/openvox-webui-prune-puppet-reports@.service` | `/usr/lib/systemd/system/` |

Steps:

1. Set `root` in `/etc/openvox-webui/prune-puppet-reports.conf`.
2. If the report directory is not `/opt/puppetlabs/server/data/puppetserver/reports`,
   run `systemctl edit openvox-webui-prune-puppet-reports@.service` and set `ReadWritePaths`.
3. `systemctl enable --now openvox-webui-prune-puppet-reports.socket`
4. Set `plugins.maintenance.puppet_reports.root` in the WebUI configuration to the
   same path and restart the WebUI.

`openvox-webui.service` needs no change. The helper requires `python3` (3.6 or
later, standard library only). Run its tests with `make test-contrib`.

If an installation cannot use systemd, the only acceptable `sudo` rule is
(root:root 0440, check with `visudo -cf`):

```
Cmnd_Alias OVW_PRUNE = /usr/libexec/openvox-webui/prune-puppet-reports serve
Defaults!OVW_PRUNE env_reset, !setenv, !requiretty, !use_pty, closefrom=3
openvox-webui ALL = (puppet : puppet) NOPASSWD: OVW_PRUNE
```

It needs `NoNewPrivileges=no`, `CAP_SETUID` and `CAP_SETGID` in the WebUI unit,
which is why the socket service is the supported way.
