---
id: 3061
title: "A store download that gets a non-standard HTTP status fails `nros setup` at once instead of retrying"
status: resolved
type: bug
severity: low
area: [cli, setup, sdk-store]
related: []
found: 2026-12-01
resolved: 2026-12-01
resolved_in: "fix/store-download-retries"
---

## What happens

The nightly's Zephyr job, 2026-12-01, died in `nros setup`. One download of
ninja from a GitHub release asset answered a non-standard status:

```text
curl: (22) The requested URL returned error: 618
```

The same URL served normally minutes later. A user on a flaky network or
behind a proxy hits the same thing.

The store's fetch already retries a transient failure (issues 2129, 2369,
2966). It gives the network a few attempts, and gives a server-side failure
(429, 5xx) a five-minute window. But it read the HTTP status as TEXT, against
a list of `429` and `500` to `504`. So 505 to 599 and any non-standard code
failed at once, the same as a 404.

## Fix

The status is classified by its NUMBER (`http_transient`):

- **408** is a network blip.
- **429, every 5xx, and any status outside 400–599** (a proxy's or CDN's own
  code) say the server cannot serve now. They are retried within the outage
  budget.
- **Every other 4xx** (404, 403, 410, 416…) is the request's fault, and fails
  at once.

A checksum mismatch and a refused floor were never retried, and still are not.
The checksum runs after the download, outside the retry, and the floor is
checked before anything is fetched.

## Tests

- **`an_http_status_is_classified_by_its_number`:** 500, 505, 520, 599, 429,
  618 and 999 are retried; 408 counts as network; 400, 401, 403, 404, 410,
  416 and 451 are not retried.
- **`a_download_rides_out_a_transient_status_and_not_a_missing_file`:** a real
  `curl` against a local server.
  - Answering 618 then 200: the download succeeds on its second request.
  - Answering 404: it fails after one request.
  - A body that does not match its checksum: fetched once, then refused.
- **Mutation:** with non-standard codes back to "fail at once", both tests
  fail.
