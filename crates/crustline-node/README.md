# Crustline node

`crustd` runs beside a game server and announces it to several Hubs. Each Hub is told independently, so one that is down does not affect the others. When the node stops, it withdraws the server from the catalogs.

> [!WARNING]
> This is an experiment. It has no player sign-in and no endpoint for players yet, and it publishes over HTTP without TLS.

```sh
crustd init --network 0011223344556677
crustd run --hub http://127.0.0.1:8080 --hub http://127.0.0.1:8081 \
  --name "My server" --game org.example.game --address 192.0.2.7:27015
```

`init` creates the identity and shows its recovery phrase once. The phrase is not stored. The file `server.identity` contains only a working key, so it has to be kept private but does not have to be backed up.

To move the server to another machine, run `crustd restore` there and enter the phrase. The ServerID stays the same, and the key on the old machine stops working as soon as the Hubs hear of the new one.
