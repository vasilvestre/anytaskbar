# opencode-quota-core

Shared crate for the OpenCode Go quota apps, without a user interface. It has two modules: the usage API client and the local credential lookup.

## Install

The crate lives in the [anytaskbar](https://github.com/vasilvestre/anytaskbar) repository:

```toml
[dependencies]
opencode-quota-core = { git = "https://github.com/vasilvestre/anytaskbar" }
```

## `api`

`api::fetch(key)` calls `GET https://opencode.ai/inference/go/v1/usage` with a 20 second timeout and returns a `Usage` value with three `Meter`s: `rolling`, `weekly` and `monthly`.

```rust
use opencode_quota_core::api::{self, FetchError};

match api::fetch(key) {
    Ok(usage) => println!("5 h: {} %", usage.rolling.used()),
    Err(FetchError::Refused) => println!("API key refused (401)"),
    Err(other) => println!("request failed: {other:?}"),
}
```

- `Meter::used()` returns the used share, capped at 0 to 100. `Meter::remaining()` returns the rest.
- `Meter::rate_limited()` is true when the status is `rate-limited`.
- `Meter::resets_at()` parses the RFC 3339 reset time, or returns `None`.
- `Meter::reset_in_secs()` returns the seconds until the reset, negative when it has passed.

`api::fetch` returns a `FetchError` instead of a message string, so each caller formats the text in its own language:

- `Network(String)`: the request failed.
- `Body(String)`: reading the response body failed.
- `Refused`: HTTP 401.
- `NoSubscription`: HTTP 403.
- `UnexpectedStatus(u16)`: any other HTTP status.
- `BadJson(String)`: the response body is not the expected JSON.

## `creds`

`creds::find_key()` returns the OpenCode Go key and, when known, the account it belongs to:
`FoundKey { key, source, account }`. `source` is the file the credential came from.

It reads the `credential` table of `opencode.db`, then `auth.json`, in `%USERPROFILE%`, `$HOME`, `$XDG_DATA_HOME` and the WSL distributions mounted under `\\wsl.localhost`. The newest file wins, so a recent login in either environment is picked up.

- On Windows the `opencode-go` integration holds a Go API key: `{"type":"key","key":"..."}`.
- On Linux the `opencode` integration holds the console OAuth session: `{"type":"oauth","access":"...","refresh":"...","expires":...,"metadata":{...}}`.
- `Account { name, usage_url }` comes from the OAuth metadata: the workspace organisation name (or the email) and the console usage page.

The OAuth token expires after about a month. `find_key()` refreshes it with the refresh token when it is expired or less than five minutes from expiry, then writes the new `access`, `refresh` and `expires` values back to `opencode.db` or `auth.json`, so the OpenCode CLI keeps a valid session. The refresh is a `POST {server}/auth/device/token` with `grant_type=refresh_token` and `client_id=opencode-cli`, the same request the CLI sends. If the refresh fails, the lookup returns the previous token and the caller sees the API refusal.

Next:

```bash
cd opencode-quota-core
cargo test
```
