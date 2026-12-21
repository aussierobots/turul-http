# Preliminary results

Measured 2026-12-21, 19:45 to 21:01, at turul-http `9cd7286` with turul-rt `6a804b8` beside it. The `.env` files do not
record turul-rt's revision; its HEAD did not move during the window.

Do not cite the load results (`rpc.tsv`):

- every request had the same id, and a stream was checked only for its number of frames and a last frame containing
  `completed`;
- nothing showed that a cancelled request had reached its handler;
- the load driver exited 0 whatever it found. Each of the 240 rows does report `failures=0` and `live_after=0`.

`compile-times.tsv` comes from the same window and does not depend on the load driver.
