/* The game of a player: talks in the room of the server.
 *
 *   crustline launch ... -- arena-client LEVEL
 *   arena-client L0 HOST PORT NAME       without Crustline
 *
 * It says every line of its standard input, and prints what the server sends. */
#include "common.h"

#include <netdb.h>
#include <poll.h>
#include <signal.h>

static int connect_to(const char *host, const char *port) {
    struct addrinfo wish = {.ai_socktype = SOCK_STREAM};
    struct addrinfo *addresses = NULL;
    if (getaddrinfo(host, port, &wish, &addresses) != 0) fail("unknown host");
    int connection = -1;
    for (struct addrinfo *next = addresses; next != NULL && connection < 0; next = next->ai_next) {
        connection = socket(next->ai_family, next->ai_socktype, next->ai_protocol);
        if (connection >= 0 && connect(connection, next->ai_addr, next->ai_addrlen) != 0) {
            close(connection);
            connection = -1;
        }
    }
    freeaddrinfo(addresses);
    if (connection < 0) fail("cannot connect to the game server");
    return connection;
}

/* Any certificate will do here. Who the server is becomes clear in
 * crust_client_prove(). */
static SSL *encrypt(int connection) {
    SSL_CTX *context = SSL_CTX_new(TLS_client_method());
    SSL_CTX_set_min_proto_version(context, TLS1_3_VERSION);
    SSL_CTX_set_verify(context, SSL_VERIFY_NONE, NULL);
    SSL *tls = SSL_new(context);
    SSL_CTX_free(context);
    SSL_set_fd(tls, connection);
    if (SSL_connect(tls) != 1) fail("no encrypted connection");
    return tls;
}

static void sign_in(struct line_connection *connection, crust_client *client, enum level level) {
    if (level == L1) {
        char *token = NULL;
        check(crust_client_token(client, &token), "token");
        send_line(connection, "TOKEN %s", token);
        crust_string_free(token);
        return;
    }
    uint8_t binding[BINDING_LENGTH];
    char line[MAX_LINE];
    char *hello = NULL;
    char *proof = NULL;
    if (!get_binding(connection->tls, binding)) fail("the connection has no binding");
    check(crust_client_hello(client, &hello), "hello");
    send_line(connection, "HELLO %s", hello);
    if (!wait_for_line(connection, line)) fail("the server has hung up");
    const char *challenge = after(line, "CHALLENGE");
    if (challenge == NULL) fail(line);
    check(crust_client_prove(client, challenge, binding, sizeof binding, &proof), "proof");
    send_line(connection, "PROOF %s", proof);
    crust_string_free(hello);
    crust_string_free(proof);
}

static void talk(struct line_connection *connection) {
    bool is_input_open = true;
    char line[MAX_LINE];
    for (;;) {
        while (take_line(connection, line)) {
            printf("%s\n", line);
            fflush(stdout);
        }
        struct pollfd sources[2] = {
            {.fd = connection->socket, .events = POLLIN},
            {.fd = is_input_open ? STDIN_FILENO : -1, .events = POLLIN},
        };
        bool is_waiting = connection->tls != NULL && SSL_pending(connection->tls) > 0;
        if (!is_waiting) poll(sources, 2, -1);
        if ((is_waiting || sources[0].revents != 0) && !receive(connection)) return;
        if (sources[1].revents != 0) {
            /* Unbuffered, so that poll() sees every line. */
            ssize_t length = read(STDIN_FILENO, line, sizeof line - 1);
            if (length <= 0) return;
            line[length] = '\0';
            for (char *next = strtok(line, "\n"); next != NULL; next = strtok(NULL, "\n")) {
                send_line(connection, "SAY %s", next);
            }
        }
    }
}

int main(int count, char **options) {
    if (count != 2 && count != 5) fail("usage: arena-client LEVEL, or arena-client L0 HOST PORT NAME");
    signal(SIGPIPE, SIG_IGN);
    enum level level = read_level(options[1]);
    struct line_connection connection = {.socket = -1};
    if (count == 5) {
        if (level != L0) fail("only L0 works without Crustline");
        connection.socket = connect_to(options[2], options[3]);
        send_line(&connection, "NAME %s", options[4]);
        talk(&connection);
        hang_up(&connection);
        return 0;
    }

    crust_client *client = NULL;
    char *info = NULL;
    char *host = NULL;
    char *port = NULL;
    char *nickname = NULL;
    check(crust_client_open(&client), "Crustline");
    check(crust_client_info(client, &info), "info");
    check(crust_json_get(info, "/addresses/0/host", &host), "host");
    check(crust_json_get(info, "/addresses/0/port", &port), "port");
    check(crust_json_get(info, "/nickname", &nickname), "nickname");
    connection.socket = connect_to(host, port);
    if (level == L2) connection.tls = encrypt(connection.socket);
    if (level == L0) {
        send_line(&connection, "NAME %s", nickname != NULL ? nickname : "somebody");
    } else {
        sign_in(&connection, client, level);
    }
    talk(&connection);

    hang_up(&connection);
    crust_string_free(nickname);
    crust_string_free(port);
    crust_string_free(host);
    crust_string_free(info);
    crust_client_close(client);
    return 0;
}
