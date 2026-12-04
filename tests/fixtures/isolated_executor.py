#!/usr/bin/env python3
"""Synthetic read-only executor; runs only under a dedicated CI account."""
import json
import os
import socket
import struct
import sys

path, core_uid, resource, request_log = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4]
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.bind(path)
os.chmod(path, 0o666)
s.listen(4)
while True:
    conn, _ = s.accept()
    with conn:
        _, uid, _ = struct.unpack('3i', conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
        if uid != core_uid:
            continue
        data = b''
        while len(data) <= 4096:
            part = conn.recv(4097 - len(data))
            if not part:
                break
            data += part
        if len(data) > 4096:
            continue
        if data:
            with open(request_log, 'ab') as log:
                log.write(data + b'\n')
        try:
            request = json.loads(data)
        except (ValueError, UnicodeDecodeError):
            continue
        if request == {'tool': 'read', 'action': 'read', 'resource': 'mock/crash', 'data_class': 'public', 'arguments': {'text': ''}}:
            os._exit(17)
        if request == {'tool': 'read', 'action': 'read', 'resource': 'mock/item', 'data_class': 'public', 'arguments': {'text': ''}}:
            with open(resource, encoding='utf-8') as fixture:
                conn.sendall(json.dumps(fixture.read(4097)).encode())
