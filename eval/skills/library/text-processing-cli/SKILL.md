---
name: text-processing-cli
description: "Transform text and data on the command line with grep, sed, awk, jq, sort, uniq and xargs."
metadata:
  tags: text, sed, awk, jq, grep, regex, json
---

# Text processing cli

## Search
`rg -n 'pattern' src/`
## Replace in files
`sed -i 's/old/new/g' *.conf`
## Columns
`awk -F: '{print $1}' /etc/passwd`
## JSON
`jq '.items[] | {name, status}' data.json`
