# sunrise-claims

Land claims for [Sunrise](https://playsunrise.net/docs/modding) servers, compatible
with [GriefPrevention](https://github.com/TechFortress/GriefPrevention) and
[Lands](https://github.com/Angeschossen/Lands) behaviour.

The crate owns the claim model, trust levels, protection queries and the command surface. It
has no server or world dependency: callers pass block coordinates and player UUIDs, and the
crate answers ownership, trust and protection questions.

## What it does

- 2D claims (full world height) and 3D claims, with parent claims and subclaims.
- Golden-shovel-style two-corner selection and one-command chunk claiming.
- Four trust levels, from doors and buttons up to granting trust:
  `Access` -> `Container` -> `Build` -> `Permission`.
- Claim-block accounting: starting balance, hourly accrual and per-claim cost, with an
  optional economy provider for buying and selling blocks.
- A protection query engine that answers build, container, PvP and explosion questions, plus
  SDK listeners that enforce those answers.
- `#![forbid(unsafe_code)]` and no server types leaking into the core API.

The default configuration grants 100 starting claim blocks, requires at least 100 blocks per
top-level claim, accrues 120 blocks per hour, allows wilderness PvP and prices blocks at 1.0
to buy / 0.5 to sell.

## Sunrise plugin SDK

| Item | Value |
| --- | --- |
| Plugin struct | `ClaimsPlugin` |
| Manifest name | `sunrise-claims` |
| API version | `ApiVersion::new(8, 0)` |
| Registered service | `ClaimsService` |
| Soft dependencies | `sunrise-vault` |
| Host hooks | seven commands, block/interact/damage/explosion listeners, player quit listener |

The crate is built against [`sunrise-plugin-sdk`](https://github.com/darkliro/sunrise-plugin-sdk)
v8.1.2; `Cargo.toml` pins the git tag `v8.1.2` and `Cargo.lock` pins the SDK to
`8.1.2`, so no local sibling checkout is required.

## Clean-room provenance

Clean-room implementation: zero upstream Java code is copied, translated, linked,
or vendored. The crate is written from scratch against the Sunrise SDK and the
documented behaviour of GriefPrevention and Lands, and aims to be compatible with
that behaviour.

On enable the plugin records its generation-bound `EffectOwner` and emits denial particles and
sounds through the host's `EffectHost` when one is available (falling back silently when the host
has no effect engine). World lookups resolve `WorldId` to the server's `WorldUuid` via the chunk
world host and fall back to the original `WorldId` when no UUID mapping exists.

`sunrise-vault` is only consulted when the crate is built with the `vault` feature; the
service is optional and the engine works without an economy.

```rust
use sunrise_claims::{ClaimsConfig, ClaimsManager};

let mut manager = ClaimsManager::new(ClaimsConfig::default());
```

## Commands

| Invocation | Aliases | Notes |
| --- | --- | --- |
| `/claim [radius] [3d]` | `/claims` | Create a claim at the sender's position; a radius uses the current claim mode. |
| `/trust <player> [access\|container\|build\|permission]` | — | Grant trust, build level by default. |
| `/accesstrust <player>` | — | Grant access trust (doors, buttons, plates). |
| `/containertrust <player>` | — | Grant container and animal trust. |
| `/permissiontrust <player>` | — | Grant permission trust, including re-trusting. |
| `/untrust <player>` | — | Revoke a player's trust. |
| `/trustlist` | — | List trusted players on the current claim. |
| `/unclaim` | `/abandonclaim` | Abandon the claim under the sender. |
| `/claimlist [player\|all]` | — | List your claims; other players or `all` need administrator context. |
| `/extendclaim <blocks> [north\|south\|east\|west\|up\|down]` | — | Grow the current claim by a number of blocks. |
| `/subdivideclaims` | — | Toggle subclaim mode for the next claim. |
| `/claimmode <golden-shovel\|chunk>` | — | Choose tool-based or chunk-based claiming. |

The plugin descriptor declares **no permission nodes**. Commands are gated by claim ownership
and trust inside the engine. The engine's administrator context exists in the library API,
but the SDK binding runs commands as a non-admin player context.

## Persistence and protection

- Claims and per-player claim-block balances are stored in `<data_dir>/claims.json` as a
  versioned snapshot (`version: 1`) of the claim table, the next claim id, and each player's
  accrued, bonus, and used claim blocks.
- Writes are atomic: a temporary file is renamed over `claims.json`, so a crash cannot leave
  a half-written claim store.
- The file is loaded on enable, saved after every successful mutating command, saved when a
  player quits, and saved again on disable. A missing file is a first start, not an error.
  Claim-block balances and accrual state survive restarts and crashes; only per-player sessions
  (claim mode, pending corner, subdivide toggle) are in-memory and start from the defaults.
- Protection listeners run at `EventPriority::High` for block break, block place, interact,
  player-versus-player damage and block explosions. They cancel the event when the query
  denies the action. All work is inline event handling; the plugin registers no scheduler
  task, so it does not depend on a particular Folia region thread.

## Embedding

```rust
use sunrise_claims::{BlockPos, ClaimDimension, ClaimsConfig, ClaimsManager};
use uuid::Uuid;

let alice = Uuid::new_v4();
let mut manager = ClaimsManager::new(ClaimsConfig::default());

let id = manager.create_claim(
    alice,
    BlockPos::new(0, 64, 0),
    BlockPos::new(9, 64, 9),
    ClaimDimension::TwoD,
    false, // administrator claim
)?;

println!("claim {} has {} blocks", id.0, manager.store.get(id).unwrap().block_count());
```

## Tests

```bash
cargo test --locked
```

Covers claim creation and overlap rules, trust levels, the protection matrix, the command
surface, economy hooks and the SDK lifecycle.

## License

[PolyForm Shield License 1.0.0](https://polyformproject.org/licenses/shield/1.0.0/), as
declared in `Cargo.toml`.
