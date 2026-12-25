/* What the server and the client of the test game share: a connection that
 * carries lines of text, encrypted at level L2.
 *
 * It uses OpenSSL and the sockets of Unix. */
#ifndef COMMON_H
#define COMMON_H

#include <crustline.h>
#include <openssl/ssl.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <unistd.h>

/* A challenge with its identity records is the longest line. */
#define MAX_LINE 16384
#define BINDING_LENGTH 32

/* How much the game leaves to Crustline, see docs/sdk.md. */
enum level { L0, L1, L2 };

struct line_connection {
    int socket;
    SSL *tls; /* NULL without encryption */
    char buffer[MAX_LINE];
    size_t length;
};

static inline void fail(const char *what) {
    fprintf(stderr, "%s\n", what);
    exit(1);
}

static inline void check(int code, const char *what) {
    if (code < 0) {
        fprintf(stderr, "%s: %s (%d)\n", what, crust_last_error(), code);
        exit(1);
    }
}

static inline enum level read_level(const char *text) {
    if (strcmp(text, "L0") == 0) return L0;
    if (strcmp(text, "L1") == 0) return L1;
    if (strcmp(text, "L2") == 0) return L2;
    fail("the level is L0, L1 or L2");
    return L0;
}

static inline void set_timeout(int socket, int seconds) {
    struct timeval time = {.tv_sec = seconds};
    setsockopt(socket, SOL_SOCKET, SO_RCVTIMEO, &time, sizeof time);
    setsockopt(socket, SOL_SOCKET, SO_SNDTIMEO, &time, sizeof time);
}

static inline bool send_line(struct line_connection *connection, const char *format, ...) {
    char line[MAX_LINE];
    va_list values;
    va_start(values, format);
    int length = vsnprintf(line, sizeof line - 1, format, values);
    va_end(values);
    if (length < 0 || (size_t)length >= sizeof line - 1) return false;
    line[length++] = '\n';
    for (int sent = 0; sent < length;) {
        int count = connection->tls
                        ? SSL_write(connection->tls, line + sent, length - sent)
                        : (int)send(connection->socket, line + sent, (size_t)(length - sent),
                                    MSG_NOSIGNAL);
        if (count <= 0) return false;
        sent += count;
    }
    return true;
}

/* Reads what has arrived. Returns false if the connection has ended. */
static inline bool receive(struct line_connection *connection) {
    size_t room = sizeof connection->buffer - connection->length;
    if (room == 0) return false; /* a line that is too long */
    char *end = connection->buffer + connection->length;
    int count = connection->tls ? SSL_read(connection->tls, end, (int)room)
                                : (int)recv(connection->socket, end, room, 0);
    if (count <= 0) return false;
    connection->length += (size_t)count;
    return true;
}

/* Takes a line that has arrived completely. `line` has MAX_LINE bytes. */
static inline bool take_line(struct line_connection *connection, char *line) {
    char *end = memchr(connection->buffer, '\n', connection->length);
    if (end == NULL) return false;
    size_t length = (size_t)(end - connection->buffer);
    memcpy(line, connection->buffer, length);
    line[length] = '\0';
    connection->length -= length + 1;
    memmove(connection->buffer, end + 1, connection->length);
    return true;
}

static inline bool wait_for_line(struct line_connection *connection, char *line) {
    while (!take_line(connection, line)) {
        if (!receive(connection)) return false;
    }
    return true;
}

/* Names the encrypted connection. Only its two ends can compute this. */
static inline bool get_binding(SSL *tls, uint8_t binding[BINDING_LENGTH]) {
    static const char label[] = "EXPORTER-Crustline-Game";
    return SSL_export_keying_material(tls, binding, BINDING_LENGTH, label, sizeof label - 1,
                                      NULL, 0, 0) == 1;
}

/* What follows `word` and a space, or NULL if the line begins otherwise. */
static inline const char *after(const char *line, const char *word) {
    size_t length = strlen(word);
    return strncmp(line, word, length) == 0 && line[length] == ' ' ? line + length + 1 : NULL;
}

static inline void hang_up(struct line_connection *connection) {
    if (connection->tls != NULL) SSL_free(connection->tls);
    close(connection->socket);
}

#endif
