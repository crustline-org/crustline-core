# Crustline client

Asks several Hubs for servers, verifies every record, merges the results and signs the player in. The library is also what the [node](../crustline-node/README.md) uses to publish.

> [!WARNING]
> This is an experiment. It stores the secret of the player without a password.

```sh
crustline servers --network 0011223344556677 --hub 'https://127.0.0.1:8443#<HubID>' --hub 'https://127.0.0.1:8444#<HubID>'
crustline find --network 0011223344556677 --hub 'https://127.0.0.1:8443#<HubID>' <ServerID>

crustline create-player --network 0011223344556677
crustline join --hub 'https://127.0.0.1:8443#<HubID>' --allow-network 127.0.0.0/8 <ServerID>
```

All Hubs are asked at the same time. After 4 seconds the client uses what has arrived, even from a Hub that stopped in the middle of its answer, and says which Hubs did not finish.

`join` saves the server. The next time it connects directly, without any Hub, and asks the Hubs only if the server is no longer at the saved address.

A server chooses the addresses in its announcement, so `join` connects only to public ones. Otherwise a server could make its players send requests into their own networks. For a server on this machine or in a local network, name the network with `--allow-network`, for example `192.168.1.0/24`.

A Hub cannot add a server that does not exist, change what a server says about itself, or hide a server that another Hub returns. Everything a server says about itself, such as its name and number of players, is only its own word.
