/* Uses the header as a plain C or C++ program would, without crustd. */
#include <crustline.h>
#include <stdio.h>
#include <string.h>

#define EXPECT(condition)                                                     \
    if (!(condition)) {                                                       \
        printf("line %d: %s (%s)\n", __LINE__, #condition, crust_last_error()); \
        return 1;                                                             \
    }

int main(void) {
    crust_node *node = NULL;
    crust_client *client = NULL;
    char *text = NULL;

    EXPECT(crust_abi_version() == CRUST_ABI_VERSION);
    EXPECT(crust_node_attach("{}", &node) == CRUST_ERR_ARGUMENT && node == NULL);
    EXPECT(strlen(crust_last_error()) > 0);
    EXPECT(crust_client_open(&client) == CRUST_ERR_NO_SESSION && client == NULL);

    /* Nothing listens at port 1, and the game goes on. */
    EXPECT(crust_node_attach("{\"token\": \"x\", \"address\": \"127.0.0.1:1\"}", &node) == CRUST_OK);
    EXPECT(crust_set_status(node, "{\"players\": 0, \"max_players\": 8}") == CRUST_OK);
    EXPECT(crust_token_verify(node, "AAAAAAAAAAAAAAAAAAAA", &text) == CRUST_ERR_UNREACHABLE);
    EXPECT(text == NULL);
    crust_node_detach(node);

    EXPECT(crust_json_get("{\"a\": [\"b\"]}", "/a/0", &text) == CRUST_OK);
    EXPECT(strcmp(text, "b") == 0);
    crust_string_free(text);
    printf("The library works.\n");
    return 0;
}
