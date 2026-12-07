# Essential skills plan

Status: planning. Skills live in the public `qwenlake-skills` repo (synced with `qwenlake skill sync`);
built-in skills stay limited to qwenlake itself and its services.

**Priority**: filled in by the user, `0` = highest. Prioritize skills for tasks models handle
poorly from built-in knowledge (e.g. UI testing, image management) over ones they already know
(e.g. git); well-known topics may still get a skill later to standardize practice across projects.

**Model knowledge (est.)**: how well current models handle the topic without a skill:
High = reliable; Medium = knows the basics, misses current tools, flags or OS specifics;
Low = often wrong, incomplete or lacks a procedure. Estimates, to support prioritization.

**OS**: `C` = common SKILL.md + `platform/linux.md` and `platform/windows.md` (only the current
OS's file is loaded and indexed); `=` = same on both; `W` / `L` = single-OS skill.
macOS is out of scope.

## Development

| # | Skill | Covers | OS | Model knowledge (est.) | Priority |
|---|---|---|---|---|---|
| D1 | `git-workflow` | branches, rebase, conflicts, bisect, stash, worktrees, undoing mistakes, history rewrite (secrets) | = | High | 2 |
| D2 | `github` | `gh`: PRs, reviews, issues, Actions logs and failures, releases | = | High | 2 |
| D3 | `debugging` | reproduce → isolate → bisect, logs, debuggers (gdb/lldb; VS debugger / WinDbg basics) | C | Medium (procedure discipline; Windows debuggers Low) | 1 |
| D4 | `testing` | test loop, writing good tests, coverage, flaky tests, per-language test commands | = | High | 2 |
| D5 | `python-dev` | uv/venv (activation differs per OS), pytest, ruff, packaging | C | High (uv: Medium) | 2 |
| D6 | `node-web-dev` | npm/pnpm, TypeScript, Vite, ESLint, dependency upgrades | = | High | 2 |
| D7 | `rust-dev` | cargo, clippy, features, cross-compiling, MSVC vs GNU toolchains, common build errors | C | High (cross/toolchains: Medium) | 2 |
| D8 | `containers` | docker/podman, compose, images, volumes, cleanup; Docker Desktop + WSL2 on Windows | C | High (Windows specifics: Medium) | 2 |
| D9 | `http-api-testing` | curl / Invoke-RestMethod, REST and GraphQL, auth headers, inspecting responses | C | High | 2 |
| D10 | `shell-scripting` | robust bash (`set -euo pipefail`, quoting); PowerShell (errors, objects, pipelines) | C | High (PowerShell edge cases: Medium) | 2 |
| D11 | `databases` | sqlite, psql, mysql: queries, migrations, backup/restore, slow queries | = | High | 1 |
| D12 | `ci-github-actions` | writing workflows, caching, matrices, debugging failed runs | = | High | 1 |
| D13 | `dotnet-dev` | C#/.NET SDK, NuGet, Windows-centric builds | C | High | 1 |
| D14 | `cpp-build` | CMake, gcc/clang vs MSVC, vcpkg/conan, linker errors | C | Medium | 1 |
| D15 | `release-packaging` | semver, changelog; tarball, deb/rpm, AppImage, MSI, winget/scoop manifests | C | Medium (MSI, winget manifests: Low) | 1 |
| D16 | `code-quality` | review checklist, safe refactoring at scale (ripgrep, ast-grep), audits (cargo/npm/pip-audit) | = | Medium | 1 |
| D17 | `android-development` ✅ 2026-12-06 | SDK command-line tools and `sdkmanager`, Gradle/AGP and JDK versions, `adb` (devices, logcat, install, shell), emulator (headless, KVM, snapshots), building and signing APKs/AABs, Compose UI tests and Espresso, common build errors | C | Medium (Gradle/AGP version churn, headless emulator: Low) | 0 |

## Design, UI and media

| # | Skill | Covers | OS | Model knowledge (est.) | Priority |
|---|---|---|---|---|---|
| U1 | `ui-testing` ✅ 2026-12-06 (hub + desktop-ui-automation, tui-testing, playwright) | web: Playwright flows, screenshots, baseline compare • desktop: AT-SPI, xdotool/ydotool (Linux), UI Automation via pwsh/pywinauto (Windows) • TUI: tmux capture-pane, ConPTY notes • verify screenshots with the vision model | C | Low (desktop/TUI: Very low) | 0 |
| U2 | `screen-capture` ✅ 2026-12-06 | screenshots and recordings: grim, gnome-screenshot, scrot (Wayland vs X11) • pwsh + .NET, Snipping Tool (Windows); for checks and bug reports | C | Low | 0 |
| U3 | `image-processing` ✅ 2026-12-06 + `photo-organization` ✅ 2026-12-06 | processing: resize, convert, crop, compose, optimise, batch; generated-image post-processing, game assets (sprite sheets, atlases, pixel art), icons (ICO, favicon, SVG raster, vectorising), photo improvement • organization: EXIF dates, rename/sort, GPS privacy, HEIC, duplicates | C | Medium-Low (IM6 vs IM7, policy, orientation, EXIF) | 0 |
| U4 | `diagrams` | Mermaid, Graphviz (PlantUML optional) → SVG/PNG, check rendering with vision | = | Medium (rendering toolchain: Low) | 1 |
| U5 | `frontend-design` | layout, typography, color and contrast, design tokens; HTML/CSS prototypes; vision critique | = | Medium | 1 |
| U6 | `accessibility-audit` | axe, Lighthouse, contrast checks, keyboard navigation | = | Medium-Low | 4 |
| U7 | `media-processing` ✅ 2026-12-06 | ffmpeg: convert, trim, extract audio, GIFs, thumbnails; audio normalization | C | Medium (flags error-prone) | 0 |
| U8 | `documents` | pandoc; PDFs (pdftotext, qpdf, merge/split); LibreOffice headless conversion | C | Medium | 2 |
| U9 | `data-wrangling` ✅ 2026-12-07 | jq/yq, CSV with duckdb or miller, log parsing | = | Medium-High | 0 |

## Systems management

| # | Skill | Covers | OS | Model knowledge (est.) | Priority |
|---|---|---|---|---|---|
| S1 | `system-triage` | "slow/broken/full": CPU, memory, disk, processes, recent errors • top/ps/journalctl/dmesg vs Get-Process/Get-Counter/Get-WinEvent | C | Medium (procedure; Windows: Medium-Low) | 1 |
| S2 | `service-management` | systemd units and timers, cron • Windows Services, sc.exe, Task Scheduler | C | Medium-High (Task Scheduler: Medium) | 2 |
| S3 | `package-management` | apt/dnf/pacman/flatpak/snap • winget/scoop/choco; find, pin, remove, hold | C | High (winget: Medium) | 2 |
| S4 | `networking` | addresses, routes, DNS, ports, connectivity, proxies, firewall rules • ip/ss/dig/nftables/ufw vs Get-NetIPConfiguration/Test-NetConnection/Resolve-DnsName/Defender Firewall | C | Medium-High (Windows: Medium) | 2 |
| S5 | `ssh-remote` | keys, config, ProxyJump, tunnels, rsync/scp, agent; OpenSSH client/server on Windows | C | High (Windows OpenSSH: Medium) | 1 |
| S6 | `storage-disks` | partitions, mounts/fstab, SMART, LVM/ZFS basics, cleanup • Get-Disk/Get-Volume, chkdsk, Storage Sense | C | Medium | 1 |
| S7 | `logs` | journald, /var/log, logrotate • Event Log queries and export | C | Medium | 1 |
| S8 | `backup-restore` | restic (both OSes), rsync/borg • robocopy, File History, VSS notes | C | Medium | 1 |
| S9 | `users-permissions` | users, groups, sudo, chmod/ACLs • local users, icacls, UAC | C | Medium (icacls/ACLs: Low) | 1 |
| S10 | `certificates-tls` | openssl, certbot/ACME, inspecting chains • Windows cert store (certutil, Cert:) | C | Medium | 1 |
| S11 | `web-servers` | nginx, Caddy, reverse proxy, TLS • IIS basics | C | High (IIS: Medium) | 1 |
| S12 | `security-hardening` | updates, fail2ban, SSH hardening • Windows Update, Defender | C | Medium | 1 |
| S13 | `virtualization` | KVM/libvirt (virsh, virt-install), VirtualBox (VBoxManage), VMware Workstation (vmrun, vmrest; Linux and Windows hosts) • Hyper-V, VMware Workstation alongside Hyper-V/WSL2 (Windows Hypervisor Platform) | C | Medium-Low (VMware CLI: Low) | 1 |
| S14 | `kubernetes` | kubectl, helm, debugging pods | = | High | 2 |
| S15 | `dotfiles-environment` | PATH and persistent environment variables, shell profiles (differ a lot per OS) | C | Medium (Windows persistence: Low) | 3 |
| S16 | `windows-registry` | reading/editing safely, export/backup, common keys | W | Medium | 1 |
| S17 | `wsl` | install, distros, networking, files across boundaries, systemd in WSL | W | Medium | 2 |
| S18 | `windows-update-and-drivers` | update state, pending reboots, driver inventory and rollback | W | Low | 1 |
| S20 | `lxd` ✅ 2026-12-07 | LXD (general, not tied to one setup): instances (containers and VMs), images and remotes, profiles, config keys and devices, storage pools and volumes, networks (bridge, OVN, macvlan), projects, snapshots, backup/export, clustering, migration; snap channels and upgrades; differences to Incus | L | Medium-Low (config keys and device options: Low) | |
| S19 | `linux-desktop` ✅ 2026-12-07 | Wayland vs X11, GNOME/KDE settings via CLI, autostart, display/input issues | L | Low-Medium | 1 |

## Order and focus (2026-12-06)

- Priority 0 order: U2 `screen-capture` → U1 `ui-testing` → U3 `image-management` →
  U7 `media-processing` → U9 `data-wrangling`.
- One skill at a time: outline proposed → user adjusts focus → research and write → test → user
  review → next skill.
- Windows lighter in first passes: Linux part deep and tested; Windows file brief (key commands,
  pitfalls), marked unverified, expanded in the Windows pass. Windows-only skills (S16, S18) wait
  for the Windows pass.

## Test environments (development and testing only, not a qwenlake runtime dependency)

- Podman (rootless, apt): tool-level skills in throwaway containers; UI tests against headless
  displays (Xvfb, headless Wayland compositor) inside containers.
- Incus (apt, Apache-2.0): full-OS system containers and KVM VMs for systems skills (systemd,
  packages, users, firewall, networking, desktop sessions, disks). Installed when the first
  systems skill starts; ephemeral instances. Removal: `apt purge incus` + `/var/lib/incus`.

## Split candidates (proposed 2026-12-06; user decides)

Broad topics where one tool has enough depth (many commands, config keys, failure modes) to be its
own skill. A general skill can stay as the entry point ("which tool, how to choose") and point to
the tool skills.

| Topic | Proposed tool skills | Why |
|---|---|---|
| S13 `virtualization` | `kvm-libvirt` (virsh, virt-install, networks, storage pools), `virtualbox` (VBoxManage), `vmware-workstation` (vmrun, vmrest, Hyper-V coexistence), `hyper-v` (PowerShell Hyper-V module) | each CLI is large and unrelated; users typically use one |
| D8 `containers` | `podman` (rootless, quadlets/systemd, pods), `docker` (engine, compose, Desktop), `incus` next to S20 `lxd` | rootless/systemd integration differs a lot; system containers are a different model |
| D11 `databases` | `postgresql` (psql, roles, pg_dump/restore, upgrades, tuning), `mysql-mariadb`, `sqlite` | each has deep, separate administration |
| S11 `web-servers` | `nginx`, `caddy`, `iis` | config languages and failure modes are unrelated |
| S8 `backup-restore` | `restic` as its own skill (repos, forget/prune policies, locks, restore tests); general skill for strategy, rsync, robocopy | restic has depth and is cross-platform |
| U7 `media-processing` | essentially `ffmpeg`; decided 2026-12-06: kept as `media-processing` (task wording retrieves better), ffmpeg in description and tags | the tool is the topic |
| S14 `kubernetes` | `kubectl` and `helm` could split later | keep together until it grows |
| U1 `ui-testing` | **approved 2026-12-06**: hub `ui-testing` (strategy, routing) + `desktop-ui-automation` (AT-SPI, UI Automation) + `tui-testing` (tmux, pexpect, VHS) + `playwright` (web; Node/TypeScript first, Python equivalents). Order: desktop → tui → playwright → hub | three unrelated tool worlds |

Not worth splitting: `package-management` (per-distro sections fit platform files), `networking`,
`ssh-remote`, `git-workflow`.

## Existing built-in skills (in the binary; not part of this plan)

`skill-authoring`, `qwenlake-config`, `session-memory`, `image-generation`, `video-generation`,
`speech-audio`, `qwencloud-account`, `web-search`.

## Decisions (2026-12-06)

- OS handling: common SKILL.md + `platform/<os>.md` loaded for the current OS (approach C);
  single-OS topics as separate skills. Frontmatter `metadata.platforms`, `metadata.requires`
  (bins, env; shown as "needs X" in search), `metadata.verified` (per-OS date or null).
  OS/distro/shell/arch line in the system prompt.
- Windows content is written now from documentation and marked unverified; verified later on a
  Windows machine.
- Testing per skill: retrieval eval queries (no regression of skill-search quality), live scenario
  tests in throwaway environments (containers or VMs with no lasting system-wide effect), research
  from current official docs with sources and date recorded.
- Repository `qwenlake-skills` is public from the start.
- Order of work: mechanism → skills by the user's priorities (Linux tested, Windows unverified)
  → Windows verification pass → remaining skills.
