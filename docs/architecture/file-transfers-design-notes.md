# File transfers: design notes

Why [File transfers](file-transfers.md) work as they do.

## Offers

- An offer lasts at most `MAX_VALID_SECONDS` (an hour). An unattended offer then stays a thing for
  the people in a call, rather than a device seeding a file to whoever joins.
- The sender's client answers acceptances by itself, so an offer works while its sender is away.

## Network

- The voice server answers STUN itself, so no third party learns who is connecting.
- TURN credentials name the offer's `record`, the id the server made, never the client's id, and
  work from at most four addresses (two interfaces, each over IPv4 and IPv6). One side then holds at
  most four allocations, and no credential can take the relay's ports.
- The relay forwards only between its own live allocations, so it never forwards to a port of its
  range on the machine that no allocation holds.
- The relay is looped back inside the server, so it needs no hairpin NAT.
- The `turn` crate keeps every nonce it hands out until a request presents it after it expires, and
  hands one to every request without credentials, so its memory would follow what anyone sends to
  the port. Its later releases sweep expired nonces but still keep each for an hour. The gate in
  front of it answers those requests with nonces that need no memory, rather than a patched copy of
  the crate, so the crate stays as released; `turn` sees only requests signed with a live transfer's
  credentials, on the one nonce it holds.
- Every allocation has an address of one family, though TURN is reached over both. A transfer's two
  relay candidates pair only when they are of one family, and nothing is ever sent to the address:
  it only names the allocation to the other side. IPv4 where the server has it, since a TURN client
  that asks for no family expects IPv4.
- The pacer drops the odd datagram with rising probability past half full, rather than only dropping
  on overflow. A data channel's congestion control then settles near the limit rather than stalling
  on a run of losses.

## The record

- Offers are recorded by the server's own id (`record`) rather than the client's, so no client can
  make its offer collide with another.
- Only holders of Moderate any community read the record, since it tells who sent what to whom in
  private calls.
