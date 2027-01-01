# Crustline desk

`crustline-desk` helps the owner of a launcher decide which pictures and servers it shows. It runs on the owner's own computer and opens a page in the browser. The page is served only within this machine.

- **To check** has the servers with pictures that nobody has looked at, each picture beside what players see now, and all that the server says.
- **All servers** has the checked servers in the order in which players see them, and then the new ones.
- **Not connected** has the servers [without a node](../crustline-hub/README.md#servers-without-a-node) that the Hubs take from the official lists of their multiplayers. You can only hide them, or bring them back.
- **Removed servers** never appear, whatever they say later. You can bring them back.
- **Journal** has all decisions.

Players see a new server at once, with its own texts, but without pictures and below the servers that you have checked. They see a picture of a server, its project or its join screen only after you have approved it. If a server changes a picture, the approved one stays until you decide. *Edit* puts texts and pictures of your own in place of those of a server or its project. They stay when the server changes its own.

*Sign and publish* gives the list to [`crust-release approve`](../../release/README.md), which signs it. Then it goes to all places in which players look: a storage zone of Bunny, from which a CDN takes it, and the Hubs. Any one of them is enough for players, because the signature and the version are what counts. Without a signature, nothing changes. The page names each place that did not get the list, and the desk tries again whenever it asks the Hubs. Pictures that the list no longer names are removed from all places, and there is no public history.

```powershell
crustline-desk --data C:\opentrack-desk\data --network 6372757374706f63 `
  --hub 'https://192.0.2.1:8443#<HubID>' --approved-key <public key> `
  --storage https://storage.bunnycdn.com/<zone>/ --storage-password C:\opentrack-desk\data\bunny-password.txt `
  --pictures https://<zone of the CDN>.b-cdn.net/pictures/
```

- `--approved-key` is a key whose signatures launchers accept. Without it, the desk collects decisions and publishes nothing. The Hubs need [the same option](../crustline-hub/README.md#the-list-of-approved-servers).
- `--storage-password` names a file with the password of the zone. It opens only this zone, and even with it nobody can change the list, only take it away.
- `--first` is a signed list to begin with, if there is no newer one anywhere.
- `--signer` names `crust-release` if it is not in the `PATH`. `--help` lists all options.

The CDN must not keep `approved.json` for long, so give that file a cache time of about a minute.

The workflow [`desk.yml`](../../.github/workflows/desk.yml) builds an archive for Windows with this program and [`start.cmd`](../../packaging/desk/start.cmd), which has all these options for the first public network, and with the first list. It also starts the desk from there on Windows.

## Releases of the node

With `--releases C:\crustline-release`, the directory in which [`crust-release`](../../release/README.md) works, the desk also releases new versions of `crustd`:

1. **Prepare** downloads the files from the draft release on GitHub, compares them with the hashes in the log of the build, and stages them. It uses the login that Git has for GitHub, and stores nothing of it.
2. **Sign** runs `crust-release sign`, once for each key. For the key of the computer, Windows asks for the PIN. For a key on a drive, `crust-release` asks for the passphrase in the terminal of the desk, so the page never sees it. Before each signature, the staged files are compared with the build again.
3. **Release** publishes and sends the result to all Hubs that are named with `--hub`.

Nodes stop accepting releases if the timestamp is older than seven days. The desk renews it once a day while it is open. *Renew every day by itself* arranges a task in Windows that does the same with `--renew`. The task starts the program from where it is, so do not move it.

The first repository, a change of keys, a renewal of the yearly signatures, priority releases and the removal of old versions are still done with `crust-release`.

## What it protects from

- **A change after the approval.** An approval counts for exactly the pictures that were on the page. If a server changes one, it needs a new one. The approved pictures are kept here, because Hubs forget them.
- **A stolen browser session or a website.** The link works once, and requests from other pages are refused. The desk never sees a key: the TPM signs, and Windows asks for the PIN.
- **A changed draft.** Anyone who can write to the repository can replace a file in a draft release. The log of the build cannot be changed, and the desk signs only what is in it. It does not protect from someone who can change the source or the workflow before the build.
- **Confusing names.** Invisible characters are made visible, and a new server with the name of a checked one is not shown until you let it in. Similar letters from another alphabet can still deceive, so look at new servers from time to time.

## What it does not do yet

- **It does not check texts.** Players see the texts of a new server before you do. Remove the server or edit it if they are bad.
- **A removed server can come back with a new identity.** It is then a new server.
- **Older launchers show only the checked servers, with whatever they say.** Those are the ones from before December 31, 2026, version 0.1.0 among them.
- **Hubs still store pictures of servers that are not approved.** Block them on each Hub with [`crustline-hub pictures`](../crustline-hub/README.md#pictures).
- **A server is removed for all its games.**

`decisions.json` and `journal.jsonl` in the directory of `--data` are worth a backup. They have no secrets, but the file with the password of the storage does.
