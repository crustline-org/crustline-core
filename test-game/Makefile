# Builds the test game against the library that Cargo has built.
PROFILE ?= debug
TARGET ?= ../target/$(PROFILE)
CFLAGS ?= -O1 -g
CFLAGS += -std=c11 -D_GNU_SOURCE -Wall -Wextra -Werror -I../crates/crustline-sdk/include
LIBRARIES = -lcrustline_sdk -lssl -lcrypto
LDFLAGS += -L$(TARGET) -Wl,-rpath,$(abspath $(TARGET))

all: build/arena-server build/arena-client

build/arena-%: %.c common.h ../crates/crustline-sdk/include/crustline.h
	mkdir -p build
	$(CC) $(CFLAGS) $< $(LDFLAGS) $(LIBRARIES) -o $@

clean:
	rm -rf build

.PHONY: all clean
