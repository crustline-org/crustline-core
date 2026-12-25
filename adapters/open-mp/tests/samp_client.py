"""A game client without a game: enough of the SA-MP protocol to join a server.

It connects, gives a nickname and records what the server says about the names
of the players. It is only for tests of the open.mp component.
"""

import random
import re
import socket
import struct
import threading
import time
from pathlib import Path

# Kinds of datagrams and messages.
AUTH_KEY = 12
CONNECTION_REQUEST = 11
RPC = 20
OPEN_CONNECTION_REQUEST = 24
OPEN_CONNECTION_REPLY = 25
OPEN_CONNECTION_COOKIE = 26
NEW_INCOMING_CONNECTION = 30
DISCONNECTION_NOTIFICATION = 32
CONNECTION_REQUEST_ACCEPTED = 34
INTERNAL_PING = 6
CONNECTED_PONG = 9

# Remote procedure calls.
SET_PLAYER_NAME = 11
PLAYER_CONNECT = 25
CLIENT_MESSAGE = 93
PLAYER_JOIN = 137
PLAYER_INIT = 139

RELIABLE = 8
WITH_ORDER = (7, 9, 10)

COOKIE_MASK = 0x6969
VERSION = 4057
RESEND = 0.3


class Bits:
    """Bits as RakNet writes them: the first bit is the highest of a byte."""

    def __init__(self, data=b""):
        self.bits = "".join(f"{byte:08b}" for byte in data)
        self.position = 0

    def bytes(self):
        padded = self.bits + "0" * (-len(self.bits) % 8)
        return bytes(int(padded[i : i + 8], 2) for i in range(0, len(padded), 8))

    def left(self):
        return len(self.bits) - self.position

    def read_bits(self, count):
        if count > self.left():
            raise EOFError
        self.position += count
        return self.bits[self.position - count : self.position]

    def read_flag(self):
        return self.read_bits(1) == "1"

    def read(self, count):
        bits = self.read_bits(count * 8)
        return bytes(int(bits[i : i + 8], 2) for i in range(0, len(bits), 8))

    def read_number(self, size):
        return int.from_bytes(self.read(size), "little")

    def read_compressed(self, size):
        for length in range(size, 1, -1):
            if not self.read_flag():
                return self.read_number(length)
        return int(self.read_bits(4 if self.read_flag() else 8), 2)

    def align_read(self):
        self.position += -self.position % 8

    def write(self, data):
        self.bits += "".join(f"{byte:08b}" for byte in data)

    def write_flag(self, flag):
        self.bits += "1" if flag else "0"

    def write_number(self, number, size):
        self.write(number.to_bytes(size, "little"))

    def write_compressed(self, number, size):
        for length in range(size, 1, -1):
            if number >> (8 * (length - 1)):
                self.write_flag(False)
                self.write_number(number, length)
                return
            self.write_flag(True)
        self.write_flag(number < 16)
        self.bits += f"{number:04b}" if number < 16 else f"{number:08b}"

    def align_write(self):
        self.bits += "0" * (-len(self.bits) % 8)


class Tables:
    """What the client has in common with the server, from its source code."""

    def __init__(self, source: Path):
        text = source.read_text()
        key = re.search(r"key\[256\]\s*=\s*\{(.*?)\}", text, re.DOTALL)
        key = [int(number, 16) for number in re.findall(r"0x[0-9A-F]{2}", key[1])]
        assert sorted(key) == list(range(256))
        self.scramble = [key.index(byte) for byte in range(256)]
        table = text[text.index("AuthTable[") :]
        self.answers = dict(re.findall(r'\{ "(\w+)", "(\w+)" \}', table))
        assert len(self.answers) > 200


class Player(threading.Thread):
    """Joins the server and stays until it is told to leave or removed."""

    def __init__(self, tables, port, name):
        super().__init__(daemon=True)
        self.tables = tables
        self.port = port
        self.name_at_start = name
        self.id = None
        # What the server says, in order: ("join" | "name", player, name).
        self.names = []
        self.messages = []
        self.is_in_game = threading.Event()
        self.has_ended = threading.Event()
        self.number = 0
        self.received = set()
        self.split = {}
        self.unconfirmed = {}
        self.leaving = False
        self.socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.socket.connect(("127.0.0.1", port))
        self.socket.settimeout(0.05)
        self.start()

    def leave(self):
        self.leaving = True
        self.has_ended.wait(5)

    def run(self):
        try:
            self.open()
            self.send(bytes([CONNECTION_REQUEST]))
            while not self.has_ended.is_set():
                if self.leaving:
                    self.send(bytes([DISCONNECTION_NOTIFICATION]))
                    time.sleep(0.1)
                    break
                try:
                    self.receive(self.socket.recv(4096))
                except TimeoutError:
                    pass
                except ConnectionError:
                    break
                now = time.monotonic()
                for number, (sent, message) in list(self.unconfirmed.items()):
                    if now - sent > RESEND:
                        self.transmit(number, message)
        finally:
            self.has_ended.set()

    def open(self):
        cookie = 0
        for _ in range(50):
            request = struct.pack("<BH", OPEN_CONNECTION_REQUEST, cookie ^ COOKIE_MASK)
            self.send_datagram(request)
            try:
                answer = self.socket.recv(4096)
            except TimeoutError:
                continue
            if answer[0] == OPEN_CONNECTION_COOKIE:
                cookie = struct.unpack("<H", answer[1:3])[0]
            elif answer[0] == OPEN_CONNECTION_REPLY:
                return
        raise ConnectionError("the server does not reply")

    def send_datagram(self, data):
        checksum = 0
        scrambled = bytearray()
        mask = (self.port ^ 0xCC) & 0xFF
        for index, byte in enumerate(data, 1):
            checksum ^= byte & 0xAA
            scrambled.append(self.tables.scramble[byte] ^ (0 if index & 1 else mask))
        self.socket.send(bytes([checksum]) + scrambled)

    def send(self, message):
        self.transmit(self.number, message)
        self.number += 1

    def transmit(self, number, message):
        self.unconfirmed[number] = (time.monotonic(), message)
        out = Bits()
        out.write_flag(False)
        out.write_number(number, 2)
        out.bits += f"{RELIABLE:04b}"
        out.write_flag(False)
        out.write_compressed(len(message) * 8, 2)
        out.align_write()
        out.write(message)
        self.send_datagram(out.bytes())

    def confirm(self, numbers):
        out = Bits()
        out.write_flag(True)
        out.write_compressed(len(numbers), 2)
        for number in numbers:
            out.write_flag(True)
            out.write_number(number, 2)
        self.send_datagram(out.bytes())

    def receive(self, datagram):
        if len(datagram) <= 2:
            return
        data = Bits(datagram)
        if data.read_flag():
            for _ in range(data.read_compressed(2)):
                is_single = data.read_flag()
                first = data.read_number(2)
                last = first if is_single else data.read_number(2)
                for number in range(first, last + 1):
                    self.unconfirmed.pop(number, None)
        confirmed, messages = [], []
        while data.left() >= 16:
            number = data.read_number(2)
            reliability = int(data.read_bits(4), 2)
            if reliability in WITH_ORDER:
                data.read_bits(5 + 16)
            part = None
            if data.read_flag():
                part = data.read_number(2), data.read_compressed(4), data.read_compressed(4)
            length = data.read_compressed(2)
            data.align_read()
            message = data.read((length + 7) // 8)
            if reliability >= RELIABLE:
                confirmed.append(number)
                if number in self.received:
                    continue
                self.received.add(number)
            if part:
                key, index, count = part
                parts = self.split.setdefault(key, {})
                parts[index] = message
                if len(parts) < count:
                    continue
                message = b"".join(parts[index] for index in range(count))
            messages.append(message)
        if confirmed:
            self.confirm(confirmed)
        for message in messages:
            self.handle(message)

    def handle(self, message):
        kind = message[0]
        if kind == AUTH_KEY:
            question = message[2 : 2 + message[1]].rstrip(b"\0").decode()
            answer = self.tables.answers[question].encode()
            self.send(bytes([AUTH_KEY, len(answer)]) + answer)
        elif kind == CONNECTION_REQUEST_ACCEPTED:
            self.id, token = struct.unpack("<HI", message[7:13])
            self.send(bytes([NEW_INCOMING_CONNECTION]) + message[1:7])
            name = self.name_at_start.encode()
            # A serial number is valid if it can be divided by 1001.
            serial = f"{1001 * random.getrandbits(100):X}".encode()
            version = b"0.3.7-R5"
            call = struct.pack("<IB", VERSION, 1) + bytes([len(name)]) + name
            call += struct.pack("<I", token ^ VERSION) + bytes([len(serial)]) + serial
            call += bytes([len(version)]) + version
            self.call(PLAYER_CONNECT, call)
        elif kind == INTERNAL_PING:
            self.send(bytes([CONNECTED_PONG]) + message[1:5] + message[1:5])
        elif kind == DISCONNECTION_NOTIFICATION:
            self.has_ended.set()
        elif kind == RPC:
            data = Bits(message[1:])
            procedure = data.read_number(1)
            size = data.read_compressed(4)
            self.handle_call(procedure, Bits(data.read(min(size, data.left()) // 8)))

    def call(self, procedure, arguments):
        out = Bits(bytes([RPC, procedure]))
        out.write_compressed(len(arguments) * 8, 4)
        out.write(arguments)
        self.send(out.bytes())

    def handle_call(self, procedure, data):
        if procedure == PLAYER_JOIN:
            player = data.read_number(2)
            data.read(5)
            self.names.append(("join", player, data.read(data.read_number(1)).decode()))
        elif procedure == SET_PLAYER_NAME:
            player = data.read_number(2)
            self.names.append(("name", player, data.read(data.read_number(1)).decode()))
        elif procedure == CLIENT_MESSAGE:
            data.read(4)
            self.messages.append(data.read(data.read_number(4)).decode("windows-1251"))
        elif procedure == PLAYER_INIT:
            self.names.append(("init", None, None))
            self.is_in_game.set()
