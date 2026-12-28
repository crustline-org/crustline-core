# Crustline desk

`crustline-desk` helps the owner of a launcher decide which servers it shows. It runs on the owner's own computer and opens a page in the browser. The page is served only within this machine.

- **To check** has new servers, and approved ones that say something else now, with both versions side by side: name, summary, mode, languages, pictures, join screen and project.
- **In the list** has the approved servers in the order in which players see them.
- **Refused** has the rejected and the blocked servers. A rejected server comes back for a new decision when it changes. A blocked one does not.
- **Journal** has all decisions.

*Sign and publish* gives the list to [`crust-release approve`](../../release/README.md), which signs it, and pushes it to the repository of the launcher. If any step fails, the clone is as it was before.

```powershell
git clone https://github.com/crustline-org/opentrack-launcher C:\opentrack-desk\launcher
crustline-desk --data C:\opentrack-desk\data --launcher C:\opentrack-desk\launcher `
  --network 6372757374706f63 --hub 'https://192.0.2.1:8443#<HubID>'
```

Use a clone that is only for the desk. Without `--launcher`, the desk collects decisions and publishes nothing. `--signer` names `crust-release` if it is not in the `PATH`. `--help` lists all options.

## What it protects from

- **A change after the approval.** An approval counts for exactly what was on the page. If a server changes, it needs a new one. The approved pictures are kept here, because Hubs forget them.
- **A stolen browser session or a website.** The link works once, and requests from other pages are refused. The desk never sees a key: the TPM signs, and Windows asks for the PIN.
- **Confusing names.** Invisible characters are made visible, and there is a warning if an approved server has the same name.

## What it does not do yet

- **Launchers do not compare texts and pictures.** The list has only the ServerIDs, so players see a change before it is approved. Until launchers compare them, approve only servers whose owners you trust.
- **Hubs still store pictures of servers that are not approved.** Block them on each Hub with [`crustline-hub pictures`](../crustline-hub/README.md#pictures).
- **The list names a server, not its games.** A server that is blocked for one game is left out completely.

`decisions.json` and `journal.jsonl` in the directory of `--data` are worth a backup. They have no secrets.
