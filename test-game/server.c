/* The server of the test game: a room in which players talk.
 *
 *   arena-server PORT LEVEL COMPAT-FILE
 *
 * The adapter token comes from the variable CRUSTLINE_TOKEN, and the address of
 * crustd from CRUSTLINE_NODE. */
#include "common.h"

#include <arpa/inet.h>
#include <netinet/in.h>
#include <openssl/evp.h>
#include <openssl/x509.h>
#include <poll.h>
#include <signal.h>

#define MAX_PLAYERS 8
/* How long somebody may take to sign in, in seconds. */
#define PATIENCE 5
/* Between two looks for events, in milliseconds. */
#define FRAME 50

struct player {
    struct line_connection connection;
    char *key;      /* identifies the person. NULL at level L0 */
    char nickname[128]; /* for people */
};

static struct player *players[MAX_PLAYERS];
static crust_node *node;
static enum level level;
static char *compat;
static volatile sig_atomic_t is_stopping;

static void stop(int signal_number) {
    (void)signal_number;
    is_stopping = 1;
}

static void tell_everybody(const char *who, const char *what) {
    printf("%s %s\n", who, what);
    fflush(stdout);
    for (int i = 0; i < MAX_PLAYERS; i++) {
        if (players[i] != NULL) send_line(&players[i]->connection, "SAY %s %s", who, what);
    }
}

static void tell_status(void) {
    int count = 0;
    for (int i = 0; i < MAX_PLAYERS; i++) count += players[i] != NULL;
    char status[MAX_LINE];
    snprintf(status, sizeof status, "{\"players\":%d,\"max_players\":%d,\"compat\":%s}", count,
             MAX_PLAYERS, compat);
    if (crust_set_status(node, status) < 0) fprintf(stderr, "status: %s\n", crust_last_error());
}

static void release(struct player *player) {
    hang_up(&player->connection);
    crust_string_free(player->key);
    free(player);
}

static void remove_player(int place, const char *what) {
    struct player *player = players[place];
    players[place] = NULL;
    if (player->key != NULL) crust_session_end(node, player->key);
    tell_everybody(player->nickname, what);
    release(player);
    tell_status();
}

/* Finds out who has connected. Fills `key` and `nickname`. */
static bool sign_in(struct player *player) {
    struct line_connection *connection = &player->connection;
    char line[MAX_LINE];
    char *result = NULL;
    int code = CRUST_ERR_REFUSED;
    if (!wait_for_line(connection, line)) return false;

    if (level == L0) {
        /* Crustline knows nothing about this player, so anybody can come. */
        const char *name = after(line, "NAME");
        if (name == NULL) return false;
        snprintf(player->nickname, sizeof player->nickname, "%.100s", name);
        return true;
    }
    if (level == L1) {
        const char *token = after(line, "TOKEN");
        if (token != NULL) code = crust_token_verify(node, token, &result);
    } else {
        const char *hello = after(line, "HELLO");
        uint8_t binding[BINDING_LENGTH];
        char *challenge = NULL;
        if (hello != NULL && get_binding(connection->tls, binding)) {
            code = crust_auth_begin(node, hello, binding, sizeof binding, &challenge);
        }
        if (code == CRUST_OK) {
            bool is_answered = send_line(connection, "CHALLENGE %s", challenge) &&
                               wait_for_line(connection, line);
            const char *proof = is_answered ? after(line, "PROOF") : NULL;
            code = proof != NULL ? crust_auth_finish(node, proof, &result) : CRUST_ERR_REFUSED;
        }
        crust_string_free(challenge);
    }

    if (code == CRUST_ERR_BANNED) {
        char *reason = NULL;
        crust_json_get(result, "/reason", &reason);
        send_line(connection, "BYE banned: %s", reason != NULL ? reason : "");
        crust_string_free(reason);
    } else if (code != CRUST_OK) {
        fprintf(stderr, "refused: %s (%d)\n", crust_last_error(), code);
        send_line(connection, "BYE refused");
    } else {
        code = crust_json_get(result, "/player", &player->key);
        char *name = NULL;
        if (crust_json_get(result, "/nickname", &name) == CRUST_OK) {
            snprintf(player->nickname, sizeof player->nickname, "%.100s", name);
        } else if (code == CRUST_OK) {
            snprintf(player->nickname, sizeof player->nickname, "player-%.8s", player->key);
        }
        crust_string_free(name);
    }
    crust_string_free(result);
    return code == CRUST_OK;
}

/* One player after the other. A real game would not let everybody wait. */
static void welcome(int listener, SSL_CTX *tls) {
    struct player *player = calloc(1, sizeof *player);
    if (player == NULL) fail("no memory");
    player->connection.socket = accept(listener, NULL, NULL);
    if (player->connection.socket < 0) {
        free(player);
        return;
    }
    set_timeout(player->connection.socket, PATIENCE);
    if (level == L2) {
        player->connection.tls = SSL_new(tls);
        SSL_set_fd(player->connection.tls, player->connection.socket);
        if (SSL_accept(player->connection.tls) != 1) {
            release(player);
            return;
        }
    }
    int place = 0;
    while (place < MAX_PLAYERS && players[place] != NULL) place++;
    if (place == MAX_PLAYERS) {
        send_line(&player->connection, "BYE full");
        release(player);
        return;
    }
    if (!sign_in(player)) {
        release(player);
        return;
    }
    send_line(&player->connection, "WELCOME %s", player->nickname);
    players[place] = player;
    tell_everybody(player->nickname, "comes in");
    tell_status();
}

static void handle_events(void) {
    char *event = NULL;
    while (crust_poll_event(node, &event) == CRUST_OK) {
        char *key = NULL;
        char *type = NULL;
        crust_json_get(event, "/type", &type);
        crust_json_get(event, "/player", &key);
        if (type != NULL && strcmp(type, "ban") == 0 && key != NULL) {
            for (int i = 0; i < MAX_PLAYERS; i++) {
                if (players[i] == NULL || players[i]->key == NULL) continue;
                if (strcmp(players[i]->key, key) != 0) continue;
                send_line(&players[i]->connection, "BYE banned");
                remove_player(i, "is banned");
            }
        } else {
            printf("event %s\n", event);
            fflush(stdout);
        }
        crust_string_free(type);
        crust_string_free(key);
        crust_string_free(event);
    }
}

/* Nobody has to trust this certificate: the sign-in proves whose it is. */
static SSL_CTX *make_tls(void) {
    SSL_CTX *tls = SSL_CTX_new(TLS_server_method());
    EVP_PKEY *key = EVP_EC_gen("P-256");
    X509 *certificate = X509_new();
    if (tls == NULL || key == NULL || certificate == NULL) fail("no TLS");
    X509_set_version(certificate, X509_VERSION_3);
    ASN1_INTEGER_set(X509_get_serialNumber(certificate), 1);
    X509_gmtime_adj(X509_getm_notBefore(certificate), -86400);
    X509_gmtime_adj(X509_getm_notAfter(certificate), 86400L * 365);
    X509_set_pubkey(certificate, key);
    if (X509_sign(certificate, key, EVP_sha256()) == 0 ||
        SSL_CTX_use_certificate(tls, certificate) != 1 || SSL_CTX_use_PrivateKey(tls, key) != 1 ||
        SSL_CTX_set_min_proto_version(tls, TLS1_3_VERSION) != 1) {
        fail("no certificate");
    }
    X509_free(certificate);
    EVP_PKEY_free(key);
    return tls;
}

static char *read_file(const char *path) {
    FILE *file = fopen(path, "r");
    if (file == NULL) fail("cannot read the file with the description");
    char *text = calloc(1, MAX_LINE / 2);
    if (text == NULL) fail("no memory");
    size_t length = fread(text, 1, MAX_LINE / 2 - 1, file);
    fclose(file);
    if (length == 0) fail("the file with the description is empty");
    return text;
}

static int listen_at(uint16_t port) {
    int listener = socket(AF_INET, SOCK_STREAM, 0);
    int yes = 1;
    setsockopt(listener, SOL_SOCKET, SO_REUSEADDR, &yes, sizeof yes);
    struct sockaddr_in address = {.sin_family = AF_INET, .sin_port = htons(port)};
    if (bind(listener, (struct sockaddr *)&address, sizeof address) != 0 ||
        listen(listener, 8) != 0) {
        fail("cannot listen");
    }
    return listener;
}

int main(int count, char **options) {
    if (count != 4) fail("usage: arena-server PORT LEVEL COMPAT-FILE");
    level = read_level(options[2]);
    compat = read_file(options[3]);
    signal(SIGPIPE, SIG_IGN);
    signal(SIGINT, stop);
    signal(SIGTERM, stop);

    const char *token = getenv("CRUSTLINE_TOKEN");
    const char *address = getenv("CRUSTLINE_NODE");
    char config[512];
    snprintf(config, sizeof config, "{\"token\":\"%s\",\"address\":\"%s\"}",
             token != NULL ? token : "", address != NULL ? address : "127.0.0.1:7444");
    if (crust_abi_version() < CRUST_ABI_VERSION) fail("the Crustline library is too old");
    check(crust_node_attach(config, &node), "crustd");
    tell_status();

    SSL_CTX *tls = level == L2 ? make_tls() : NULL;
    int listener = listen_at((uint16_t)atoi(options[1]));
    printf("ready\n");
    fflush(stdout);
    while (!is_stopping) {
        struct pollfd sockets[MAX_PLAYERS + 1] = {{.fd = listener, .events = POLLIN}};
        for (int i = 0; i < MAX_PLAYERS; i++) {
            int socket = players[i] != NULL ? players[i]->connection.socket : -1;
            sockets[i + 1] = (struct pollfd){.fd = socket, .events = POLLIN};
        }
        poll(sockets, MAX_PLAYERS + 1, FRAME);
        handle_events();
        for (int i = 0; i < MAX_PLAYERS; i++) {
            struct player *player = players[i];
            bool has_news = sockets[i + 1].revents != 0;
            if (player == NULL || player->connection.socket != sockets[i + 1].fd || !has_news) {
                continue;
            }
            if (!receive(&player->connection)) {
                remove_player(i, "leaves");
                continue;
            }
            char line[MAX_LINE];
            while (take_line(&player->connection, line)) {
                const char *text = after(line, "SAY");
                if (text != NULL) tell_everybody(player->nickname, text);
            }
        }
        if (sockets[0].revents != 0) welcome(listener, tls);
    }
    for (int i = 0; i < MAX_PLAYERS; i++) {
        if (players[i] != NULL) remove_player(i, "leaves");
    }
    crust_node_detach(node);
    SSL_CTX_free(tls);
    close(listener);
    free(compat);
    printf("stopped\n");
    return 0;
}
