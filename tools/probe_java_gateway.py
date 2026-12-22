"""Loopback offline integration probe for an isolated test gateway."""
import socket
from java_gateway import protocols
import sys
from io import BytesIO


def var(n):
    return bytes([n]) if n < 128 else bytes([128 | n & 127]) + var(n >> 7)


def field(data):
    return var(len(data)) + data


def readvar(stream):
    result = 0
    for shift in range(0, 35, 7):
        b = stream.read(1)
        if not b:
            raise EOFError("Disconnected")
        result |= (b[0] & 127) << shift
        if b[0] < 128:
            return result
    raise ValueError("Invalid VarInt")


def probe(protocol, capture=None):
    registries = []
    with socket.create_connection(("127.0.0.1", 25567 if capture else 25565), timeout=12) as sock, sock.makefile("rb") as stream:
        def send(packet, data=b""):
            sock.sendall(field(var(packet) + data))

        def receive():
            length = readvar(stream)
            if not 0 < length < 2**21:
                raise ValueError(length)
            data = stream.read(length)
            if len(data) != length:
                raise EOFError("Truncated packet")
            frame = BytesIO(data)
            return readvar(frame), frame.read()

        send(0, var(protocol) + field(b"localhost") + b"\x63\xdd\x02")
        extra = b""
        if protocol >= 764:
            extra = bytes(16)
        elif protocol >= 759:
            extra = bytes(1 if protocol in (759, 761, 762, 763) else 2)
        send(0, field(f"Probe{protocol}".encode()) + extra)
        packet, payload = receive()
        if packet != 2:
            raise ValueError((packet, payload[:200]))
        if protocol >= 764:
            send(3)
            finish = 3 if protocol >= 766 else 2
            for _ in range(256):
                packet, payload = receive()
                if packet == finish:
                    send(finish)
                    break
                if capture and packet == 7:
                    registries.append(payload)
                if protocol >= 766 and packet in (14, 15):
                    if b"minecraft" in payload and b"core" in payload:
                        send(7, b"\0")
            else:
                raise ValueError("Configuration did not finish")
        if capture:
            if not registries:
                raise ValueError("Missing registry data")
            with open(capture, "xb") as output:
                output.write(b"MCSREG777" + len(registries).to_bytes(4))
                for data in registries:
                    output.write(len(data).to_bytes(4) + data)
            return
        for _ in range(12):
            packet, payload = receive()
            if b"minecraft:overworld" in payload and b"minecraft:the_nether" in payload:
                print(f"protocol {protocol} received Join Game id={packet} bytes={len(payload)}")
                return
        raise ValueError("Missing Join Game dimension list")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--capture"]:
        probe(777, sys.argv[2])
    else:
        for version in sys.argv[1:] or protocols():
            print(version, flush=True)
            probe(protocols()[version])
