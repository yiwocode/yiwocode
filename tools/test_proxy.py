"""Single-hop HTTPS fixture restricted to two disposable loopback sockets."""

import asyncio
from contextlib import suppress
import ssl
import threading


def start(case, listener, backend, root, identity):
    edge = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    # Always use fresh TLS sessions in this single-request fixture.
    edge.num_tickets = 0
    edge.load_cert_chain(root / "server.pem", root / "server.key")
    authority = f"127.0.0.1:{listener.getsockname()[1]}".encode()
    ready = threading.Event()
    shutdown = threading.Event()

    async def copy(reader, writer):
        while data := await reader.read(16384):
            writer.write(data)
            await writer.drain()

    async def serve(reader, writer):
        upstream = None
        pipes = []
        try:
            request = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), timeout=5)
            lines = request[:-4].split(b"\r\n")
            # Strip all incoming forwarding fields. Only the test listener sets them.
            lines = [line for line in lines if not line.lower().startswith(
                (b"forwarded:", b"x-real-ip:", b"x-forwarded-"))]
            lines.extend((b"X-Forwarded-Host: " + authority, b"X-Forwarded-Proto: https",
                          b"X-Forwarded-For: " + writer.get_extra_info("peername")[0].encode()))
            response, upstream = await asyncio.open_connection(
                "127.0.0.1", backend[1], ssl=identity, ssl_handshake_timeout=5)
            upstream.write(b"\r\n".join(lines) + b"\r\n\r\n")
            await upstream.drain()
            pipes = [asyncio.create_task(copy(reader, upstream)), asyncio.create_task(copy(response, writer))]
            await asyncio.wait(pipes, timeout=12, return_when=asyncio.FIRST_COMPLETED)
        except (OSError, asyncio.TimeoutError, asyncio.IncompleteReadError):
            pass
        finally:
            for pipe in pipes:
                pipe.cancel()
            if pipes:
                await asyncio.gather(*pipes, return_exceptions=True)
            for stream in (upstream, writer):
                if stream is not None:
                    stream.close()
                    with suppress(OSError, asyncio.TimeoutError):
                        await asyncio.wait_for(stream.wait_closed(), timeout=1)

    async def main():
        async with await asyncio.start_server(serve, sock=listener, ssl=edge, ssl_handshake_timeout=5):
            ready.set()
            while not shutdown.is_set():
                await asyncio.sleep(0.02)

    worker = threading.Thread(target=lambda: asyncio.run(main()), daemon=True)
    worker.start()

    def stop():
        shutdown.set()
        worker.join(timeout=5)
        case.assertFalse(worker.is_alive())

    case.addCleanup(stop)
    case.assertTrue(ready.wait(timeout=5))
