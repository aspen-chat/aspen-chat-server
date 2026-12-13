"""An authenticator app held in software, for scripts that sign in with a second factor."""

from __future__ import annotations

import base64
import hashlib
import hmac
import struct
import time


def totp(secret: str, step_offset: int = 0) -> str:
    """The RFC 6238 code for `secret` (base32) at the current step plus `step_offset`. The server
    takes a code once per step and accepts the next step's as drift, so a second code within one
    step is `step_offset=1`'s."""
    key = base64.b32decode(secret + "=" * (-len(secret) % 8))
    counter = int(time.time()) // 30 + step_offset
    digest = hmac.new(key, struct.pack(">Q", counter), hashlib.sha1).digest()
    offset = digest[-1] & 0x0F
    value = struct.unpack(">I", digest[offset:offset + 4])[0] & 0x7FFFFFFF
    return f"{value % 1_000_000:06d}"
