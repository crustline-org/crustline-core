/*
 * Crustline library, C interface.
 * SPDX-License-Identifier: MIT OR Apache-2.0
 *
 * A game server uses the functions that take a crust_node. They talk to the
 * program `crustd` beside it. The game of a player uses the functions that take
 * a crust_client. They talk to the program that has started the game.
 *
 * Rules for all functions:
 *
 * - They return CRUST_OK or another code from below. After a negative one,
 *   crust_last_error() explains it.
 * - Texts are UTF-8 and end with a zero byte. "JSON" means a JSON object on one
 *   line. Ignore fields that you do not know: later versions add some.
 * - A text that a function returns through a char ** belongs to you. Release it
 *   with crust_string_free(). It is NULL if there is none.
 * - They can be called from any thread, except that nothing may use an object
 *   while or after crust_node_detach() or crust_client_close() releases it.
 * - The library never calls you, installs no signal handlers and opens no
 *   connection to another machine.
 */
#ifndef CRUSTLINE_H
#define CRUSTLINE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Grows when functions are added. Functions are never removed or changed. */
#define CRUST_ABI_VERSION 1

enum {
    CRUST_OK = 0,
    CRUST_NOTHING = 1,          /* there is no event or no such value */
    CRUST_ERR_ARGUMENT = -1,    /* something passed to the function is wrong */
    CRUST_ERR_UNREACHABLE = -2, /* the other program does not answer */
    CRUST_ERR_NO_ACCESS = -3,   /* the adapter token is wrong or lacks a right */
    CRUST_ERR_REFUSED = -4,     /* the player has not proven who they are */
    CRUST_ERR_BANNED = -5,      /* the player is banned */
    CRUST_ERR_INTERNAL = -6,    /* the library or the other program has failed */
    CRUST_ERR_NO_SESSION = -7   /* the game was not started by Crustline */
};

typedef struct crust_node crust_node;
typedef struct crust_client crust_client;

/* The version of the loaded library. Compare it with CRUST_ABI_VERSION: a
 * library with a lower one lacks functions of this header. */
uint32_t crust_abi_version(void);

/* What the last failure in this thread was about, for people. Valid until the
 * next call of the library in this thread. Do not release it. */
const char *crust_last_error(void);

void crust_string_free(char *text);

/* Reads one value from JSON, for programs without a JSON library. `path` is a
 * JSON pointer (RFC 6901), such as "/player" or "/addresses/0/host". Texts come
 * without quotes, other values as JSON. CRUST_NOTHING if the value is missing
 * or null. */
int crust_json_get(const char *json, const char *path, char **value);

/* ---- Game server ------------------------------------------------------- */

/* Connects to crustd. `config` is JSON:
 *
 *   {"token": "...", "address": "127.0.0.1:7444"}
 *
 * `token` is what `crustd adapter add NAME` prints. `address` can be left out.
 * Succeeds even if crustd does not run yet: the library keeps trying in the
 * background and reports the result as events. */
int crust_node_attach(const char *config, crust_node **node);

/* Disconnects and releases the object. Takes about a second at most. */
void crust_node_detach(crust_node *node);

/* Tells crustd about the server. Call it after each change. Returns at once,
 * and the library repeats the status by itself. `status` is JSON:
 *
 *   {"name": "My server", "players": 3, "max_players": 50, "compat": {...}}
 *
 * `name` and `compat` can be left out. `compat` says which games fit the
 * server, see docs/sdk.md. */
int crust_set_status(crust_node *node, const char *status);

/* Lets a player in with the token that their game has sent. Call it once for
 * each player who connects. `player` gets JSON:
 *
 *   {"player": "3f1c...", "nickname": "Alice", "is_new": true}
 *
 * `player` in it is the only thing that identifies the person. The nickname can
 * be null, and others can have the same.
 *
 * CRUST_ERR_REFUSED: the token is unknown, used or too old.
 * CRUST_ERR_BANNED: `player` gets {"reason": "...", "expires": 1798830000000},
 * where null means a ban without an end.
 *
 * Waits for crustd for at most about a second. After any failure, do not let
 * the player in. */
int crust_token_verify(crust_node *node, const char *token, char **player);

/* The two steps of a sign-in inside an encrypted connection of the game. It is
 * safer than a token, because nobody can use a stolen message.
 *
 * `hello` and `proof` come from the player's game, `challenge` goes there.
 * `binding` names the connection, 16 to 1024 bytes. Both ends must compute the
 * same value, and nobody else can know it: with TLS 1.3, export 32 bytes of
 * keying material (RFC 8446, section 7.5), for example with
 * SSL_export_keying_material(). Never send it.
 *
 * crust_auth_finish returns the same as crust_token_verify. */
int crust_auth_begin(crust_node *node, const char *hello,
                     const uint8_t *binding, size_t binding_length,
                     char **challenge);
int crust_auth_finish(crust_node *node, const char *proof, char **player);

/* The player has left. `player` is the value from the JSON above. */
int crust_session_end(crust_node *node, const char *player);

/* Takes the next event. Call it regularly, for example in every frame, until it
 * returns CRUST_NOTHING. It never waits. `event` gets JSON with a "type":
 *
 *   {"type": "ban", "player": "3f1c...", "reason": "...", "expires": null}
 *       Remove this player if they are in the game. Can come twice.
 *   {"type": "connected"}
 *       The connection to crustd works now.
 *   {"type": "problem", "code": -2, "message": "..."}
 *       Something in the background fails. The library tries again.
 */
int crust_poll_event(crust_node *node, char **event);

/* ---- Game of a player --------------------------------------------------- */

/* Finds the player's program that has started this game. CRUST_ERR_NO_SESSION
 * means that the game was started in another way. */
int crust_client_open(crust_client **client);
void crust_client_close(crust_client *client);

/* About the server that the player has chosen, as JSON:
 *
 *   {"server_id": "...", "game": "org.example.game", "name": "My server",
 *    "nickname": "Alice", "language": "en",
 *    "addresses": [{"transport": "udp", "host": "192.0.2.7", "port": 27015}]}
 *
 * The best address comes first. `language` is what the player reads, or null
 * if the game should follow the system. */
int crust_client_info(crust_client *client, char **info);

/* Signs in and gets a token for crust_token_verify. It works once and for five
 * minutes, so ask just before the game connects, and again for each connection.
 * Can take several seconds: call it outside of the main thread. */
int crust_client_token(crust_client *client, char **token);

/* The player's side of crust_auth_begin and crust_auth_finish:
 *
 * 1. Send `hello` to the server.
 * 2. Pass the challenge that comes back, and the binding, to crust_client_prove.
 *    CRUST_ERR_REFUSED means that the connection does not end at the server that
 *    the player has chosen. Close it.
 * 3. Send `proof` to the server. */
int crust_client_hello(crust_client *client, char **hello);
int crust_client_prove(crust_client *client, const char *challenge,
                       const uint8_t *binding, size_t binding_length,
                       char **proof);

/* For a list of servers inside the game. Only a launcher offers it: from
 * another program both calls return CRUST_ERR_NO_ACCESS.
 *
 *   {"servers": [{"server_id": "...", "name": "My server", "players": 12,
 *                 "max_players": 100, "languages": ["en"], "mode": "Roleplay",
 *                 "fit": "yes", "reasons": [], "ban": null,
 *                 "is_favourite": false, "is_current": true}]}
 *
 * `fit` is "yes", "no" or "unknown". `ban` is null or {"reason", "expires"}.
 * Names and reasons are the word of the server: show them as plain text.
 *
 * crust_client_choose moves the player to another server of the list. Close
 * the connection to the old server first. Afterwards crust_client_info, tokens
 * and proofs are for the new server, and `info` is what crust_client_info
 * returns. CRUST_ERR_REFUSED means that the player cannot join there, and
 * nothing has changed. Both calls can take several seconds. */
int crust_client_servers(crust_client *client, char **servers);
int crust_client_choose(crust_client *client, const char *server_id,
                        char **info);

#ifdef __cplusplus
}
#endif

#endif
