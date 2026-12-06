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
| D1 | `git-workflow` | branches, rebase, conflicts, bisect, stash, worktrees, undoing mistakes, history rewrite (secrets) | = | High | |
| D2 | `github` | `gh`: PRs, reviews, issues, Actions logs and failures, releases | = | High | |
| D3 | `debugging` | reproduce → isolate → bisect, logs, debuggers (gdb/lldb; VS debugger / WinDbg basics) | C | Medium (procedure discipline; Windows debuggers Low) | |
| D4 | `testing` | test loop, writing good tests, coverage, flaky tests, per-language test commands | = | High | |
| D5 | `python-dev` | uv/venv (activation differs per OS), pytest, ruff, packaging | C | High (uv: Medium) | |
| D6 | `node-web-dev` | npm/pnpm, TypeScript, Vite, ESLint, dependency upgrades | = | High | |
| D7 | `rust-dev` | cargo, clippy, features, cross-compiling, MSVC vs GNU toolchains, common build errors | C | High (cross/toolchains: Medium) | |
| D8 | `containers` | docker/podman, compose, images, volumes, cleanup; Docker Desktop + WSL2 on Windows | C | High (Windows specifics: Medium) | |
| D9 | `http-api-testing` | curl / Invoke-RestMethod, REST and GraphQL, auth headers, inspecting responses | C | High | |
| D10 | `shell-scripting` | robust bash (`set -euo pipefail`, quoting); PowerShell (errors, objects, pipelines) | C | High (PowerShell edge cases: Medium) | |
| D11 | `databases` | sqlite, psql, mysql: queries, migrations, backup/restore, slow queries | = | High | |
| D12 | `ci-github-actions` | writing workflows, caching, matrices, debugging failed runs | = | High | |
| D13 | `dotnet-dev` | C#/.NET SDK, NuGet, Windows-centric builds | C | High | |
| D14 | `cpp-build` | CMake, gcc/clang vs MSVC, vcpkg/conan, linker errors | C | Medium | |
| D15 | `release-packaging` | semver, changelog; tarball, deb/rpm, AppImage, MSI, winget/scoop manifests | C | Medium (MSI, winget manifests: Low) | |
| D16 | `code-quality` | review checklist, safe refactoring at scale (ripgrep, ast-grep), audits (cargo/npm/pip-audit) | = | Medium | |

## Design, UI and media

| # | Skill | Covers | OS | Model knowledge (est.) | Priority |
|---|---|---|---|---|---|
| U1 | `ui-testing` | web: Playwright flows, screenshots, baseline compare • desktop: AT-SPI, xdotool/ydotool (Linux), UI Automation via pwsh/pywinauto (Windows) • TUI: tmux capture-pane, ConPTY notes • verify screenshots with the vision model | C | Low (desktop/TUI: Very low) | |
| U2 | `screen-capture` | screenshots and recordings: grim, gnome-screenshot, scrot (Wayland vs X11) • pwsh + .NET, Snipping Tool (Windows); for checks and bug reports | C | Low | |
| U3 | `image-management` | ImageMagick/libvips: resize, convert, optimize, crop, contact sheets; EXIF (exiftool); rename by date; duplicates; organizing photo folders | C | Medium-Low (batch workflows, IM6 vs IM7, EXIF) | |
| U4 | `diagrams` | Mermaid, Graphviz (PlantUML optional) → SVG/PNG, check rendering with vision | = | Medium (rendering toolchain: Low) | |
| U5 | `frontend-design` | layout, typography, color and contrast, design tokens; HTML/CSS prototypes; vision critique | = | Medium | |
| U6 | `accessibility-audit` | axe, Lighthouse, contrast checks, keyboard navigation | = | Medium-Low | |
| U7 | `media-processing` | ffmpeg: convert, trim, extract audio, GIFs, thumbnails; audio normalization | C | Medium (flags error-prone) | |
| U8 | `documents` | pandoc; PDFs (pdftotext, qpdf, merge/split); LibreOffice headless conversion | C | Medium | |
| U9 | `data-wrangling` | jq/yq, CSV with duckdb or miller, log parsing | = | Medium-High | |

## Systems management

| # | Skill | Covers | OS | Model knowledge (est.) | Priority |
|---|---|---|---|---|---|
| S1 | `system-triage` | "slow/broken/full": CPU, memory, disk, processes, recent errors • top/ps/journalctl/dmesg vs Get-Process/Get-Counter/Get-WinEvent | C | Medium (procedure; Windows: Medium-Low) | |
| S2 | `service-management` | systemd units and timers, cron • Windows Services, sc.exe, Task Scheduler | C | Medium-High (Task Scheduler: Medium) | |
| S3 | `package-management` | apt/dnf/pacman/flatpak/snap • winget/scoop/choco; find, pin, remove, hold | C | High (winget: Medium) | |
| S4 | `networking` | addresses, routes, DNS, ports, connectivity, proxies, firewall rules • ip/ss/dig/nftables/ufw vs Get-NetIPConfiguration/Test-NetConnection/Resolve-DnsName/Defender Firewall | C | Medium-High (Windows: Medium) | |
| S5 | `ssh-remote` | keys, config, ProxyJump, tunnels, rsync/scp, agent; OpenSSH client/server on Windows | C | High (Windows OpenSSH: Medium) | |
| S6 | `storage-disks` | partitions, mounts/fstab, SMART, LVM/ZFS basics, cleanup • Get-Disk/Get-Volume, chkdsk, Storage Sense | C | Medium | |
| S7 | `logs` | journald, /var/log, logrotate • Event Log queries and export | C | Medium | |
| S8 | `backup-restore` | restic (both OSes), rsync/borg • robocopy, File History, VSS notes | C | Medium | |
| S9 | `users-permissions` | users, groups, sudo, chmod/ACLs • local users, icacls, UAC | C | Medium (icacls/ACLs: Low) | |
| S10 | `certificates-tls` | openssl, certbot/ACME, inspecting chains • Windows cert store (certutil, Cert:) | C | Medium | |
| S11 | `web-servers` | nginx, Caddy, reverse proxy, TLS • IIS basics | C | High (IIS: Medium) | |
| S12 | `security-hardening` | updates, fail2ban, SSH hardening • Windows Update, Defender | C | Medium | |
| S13 | `virtualization` | KVM/libvirt, VirtualBox • Hyper-V | C | Medium-Low | |
| S14 | `kubernetes` | kubectl, helm, debugging pods | = | High | |
| S15 | `dotfiles-environment` | PATH and persistent environment variables, shell profiles (differ a lot per OS) | C | Medium (Windows persistence: Low) | |
| S16 | `windows-registry` | reading/editing safely, export/backup, common keys | W | Medium | |
| S17 | `wsl` | install, distros, networking, files across boundaries, systemd in WSL | W | Medium | |
| S18 | `windows-update-and-drivers` | update state, pending reboots, driver inventory and rollback | W | Low | |
| S19 | `linux-desktop` | Wayland vs X11, GNOME/KDE settings via CLI, autostart, display/input issues | L | Low-Medium | |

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
