# Crustline client

Asks several Hubs for servers, verifies every record and merges the results. The library is also what the [node](../crustline-node/README.md) uses to publish.

> [!WARNING]
> This is an experiment. It cannot sign in to servers yet, and it reads Hubs over HTTP without TLS.

```sh
crustline servers --network 0011223344556677 --hub http://127.0.0.1:8080 --hub http://127.0.0.1:8081
crustline find --network 0011223344556677 --hub http://127.0.0.1:8080 <ServerID>
```

A Hub cannot add a server that does not exist, change what a server says about itself, or hide a server that another Hub returns. Everything a server says about itself, such as its name and number of players, is only its own word.
