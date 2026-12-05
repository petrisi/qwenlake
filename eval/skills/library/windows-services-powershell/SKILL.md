---
name: windows-services-powershell
description: "Manage Windows services, scheduled tasks, event logs and processes with PowerShell."
metadata:
  tags: windows, powershell, services, event log
---

# Windows services powershell

## Services
`Get-Service *sql*`, `Restart-Service -Name W3SVC`, `Set-Service -Name X -StartupType Automatic`
## Event logs
`Get-WinEvent -LogName System -MaxEvents 50 | Where-Object LevelDisplayName -eq Error`
## Processes
`Get-Process | Sort-Object CPU -Descending | Select-Object -First 10`
