import base64
import hashlib
import json
import struct
import unittest
from unittest.mock import patch

from debugclient import _cdp_send_ws_batch, chrome_fonts


def frame(opcode, payload, final=True):
    prefix = bytes([(0x80 if final else 0) | opcode])
    if len(payload) < 126:
        return prefix + bytes([len(payload)]) + payload
    return prefix + bytes([126]) + struct.pack('>H', len(payload)) + payload


class FakeConnection:
    def __init__(self, invalid_handshake=False, eof=False):
        self.incoming = bytearray()
        self.commands = []
        self.closed = False
        self.pongs = []
        self.invalid_handshake = invalid_handshake
        self.eof = eof

    def __enter__(self):
        return self

    def __exit__(self, *args):
        self.closed = True

    def sendall(self, data):
        if data.startswith(b'GET '):
            key = data.split(b'Sec-WebSocket-Key: ')[1].split(b'\r\n')[0]
            accept = base64.b64encode(hashlib.sha1(
                key + b'258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest())
            if self.invalid_handshake:
                accept = b'incorrect'
            self.incoming.extend(b'HTTP/1.1 101 Switching Protocols\r\nSec-WebSocket-Accept: '
                                 + accept + b'\r\n\r\n')
            self.incoming.extend(frame(1, b'{"method":"Runtime.ready"}'))
            return
        assert data[1] & 0x80, 'Client frames must be masked'
        length, offset = data[1] & 0x7f, 2
        if length == 126:
            length, offset = struct.unpack('>H', data[2:4])[0], 4
        elif length == 127:
            length, offset = struct.unpack('>Q', data[2:10])[0], 10
        mask = data[offset:offset + 4]
        payload = bytes(value ^ mask[index % 4]
                        for index, value in enumerate(data[offset + 4:offset + 4 + length]))
        if data[0] & 0x0f == 10:
            self.pongs.append(payload)
            return
        command = json.loads(payload)
        self.commands.append(command)
        if not self.eof:
            response = json.dumps({'id':command['id'], 'result':{'method':command['method']}}).encode()
            midpoint = len(response) // 2
            self.incoming.extend(frame(1, response[:midpoint], final=False))
            self.incoming.extend(frame(9, b'alive'))
            self.incoming.extend(frame(0, response[midpoint:]))

    def recv(self, count):
        result = bytes(self.incoming[:count])
        del self.incoming[:count]
        return result


class CDPTransportTests(unittest.TestCase):
    def test_batch_resolves_parameters_from_same_session_results(self):
        connection = FakeConnection()
        commands = [('DOM.getDocument', {}),
                    ('DOM.querySelector', lambda prior: {'from': prior[-1]['result']['method']})]
        with patch('socket.create_connection', return_value=connection):
            _cdp_send_ws_batch('ws://127.0.0.1:9585/devtools/page/test', commands)
        self.assertEqual(connection.commands[1]['params'], {'from': 'DOM.getDocument'})

    def test_fonts_resolves_document_and_element_ids_in_one_session(self):
        with patch('debugclient.DebugClient') as client, \
             patch('debugclient._cdp_ws_url', return_value='ws://localhost/page'), \
             patch('debugclient._cdp_send_ws_batch') as batch:
            client.return_value.__enter__.return_value.raw.return_value = {'chrome_port': 9585}
            batch.return_value = [{'result': {'fonts': [{'familyName': 'Noto Sans Myanmar'}]}}]
            result = chrome_fonts(9584, '.myanmar')
            commands = batch.call_args.args[1]
            self.assertEqual(commands[3][1]([{'result': {'root': {'nodeId': 10}}}]),
                             {'nodeId': 10, 'selector': '.myanmar'})
            self.assertEqual(commands[4][1]([{'result': {'nodeId': 11}}]), {'nodeId': 11})
            with self.assertRaises(ValueError):
                commands[4][1]([{'result': {'nodeId': 0}}])
            self.assertEqual(result['fonts'][0]['familyName'], 'Noto Sans Myanmar')

    def test_batch_keeps_connection_and_matches_ids_through_events_and_fragments(self):
        connection = FakeConnection()
        commands = [('Emulation.setDeviceMetricsOverride', {'height':820}),
                    ('Runtime.evaluate', {'expression':'window.innerHeight'})]
        with patch('socket.create_connection', return_value=connection) as connect:
            results = _cdp_send_ws_batch('ws://127.0.0.1:9585/devtools/page/test', commands)
        connect.assert_called_once()
        self.assertEqual([result['id'] for result in results], [1, 2])
        self.assertEqual([result['result']['method'] for result in results], [item[0] for item in commands])
        self.assertEqual(connection.pongs, [b'alive', b'alive'])
        self.assertTrue(connection.closed)

    def test_invalid_handshake_closes_connection(self):
        connection = FakeConnection(invalid_handshake=True)
        with patch('socket.create_connection', return_value=connection):
            with self.assertRaises(ConnectionError):
                _cdp_send_ws_batch('ws://127.0.0.1:9585/test', [('Runtime.evaluate', {})])
        self.assertTrue(connection.closed)

    def test_eof_during_response_is_terminal_not_an_infinite_read_loop(self):
        connection = FakeConnection(eof=True)
        with patch('socket.create_connection', return_value=connection):
            with self.assertRaises(ConnectionError):
                _cdp_send_ws_batch('ws://127.0.0.1:9585/test', [('Runtime.evaluate', {})])
        self.assertTrue(connection.closed)
