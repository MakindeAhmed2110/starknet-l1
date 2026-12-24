# 13 — Pragma data feeds

## Role

Pragma is the oracle CircuitX reads for Starknet crypto prices. It aggregates publisher data on-chain and returns a median. CircuitX treats that response as **input**, not as a price that is safe to use unread.

This note follows Pragma’s own consumer guidance: [Quickstart](https://docs.pragma.build/starknet/quickstart), [Consuming Data](https://docs.pragma.build/starknet/development), [Assets](https://docs.pragma.build/starknet/assets), [Risks](https://docs.pragma.build/starknet/risks), [Architecture](https://docs.pragma.build/starknet/architecture), [TWAP](https://docs.pragma.build/starknet/advanced/twap), and [Volatility](https://docs.pragma.build/starknet/advanced/volatility).

Pragma’s contracts live on current Starknet. Until prices are available on the post-quantum path, the matcher reads them from that network, or from a relay of those reads, and commits the validated result into the batch. The checks below stay the same either way.

## How a Pragma price is formed

From [Pragma architecture](https://docs.pragma.build/starknet/architecture):

1. Publishers submit signed, timestamped prices from sources such as exchanges and market makers.
2. For each source, Pragma takes the **median of publisher submissions**. That median becomes the source price.
3. A consumer read aggregates across sources. CircuitX uses the **median**, not the mean.

```text
publishers ──► per-source median ──► median across sources ──► PragmaPricesResponse
```

The median is harder to move than a mean: one bad source does not pull the result the way an average would. It is still only as good as the sources behind it. Thin pairs remain manipulable at the market, which is why Pragma publishes a risk tier per feed.

Contracts involved:

| Contract | Job |
| --- | --- |
| **Publisher registry** | Publishers and their addresses. Updated rarely |
| **Oracle implementation** | Stores and aggregates the streams |
| **Oracle proxy** | The address consumers call |
| **Summary stats** | Computational feeds: TWAP and realized volatility |

Documented oracle addresses:

| Network | Oracle |
| --- | --- |
| Starknet mainnet | `0x2a85bd616f912537c50a49a4076db02c00b29b2cdc8a197ce92ed1837fa875b` |
| Starknet Sepolia | `0x36031daa264c24520b11d93af622c848b2499b66b41d611bac95e13cfca131a` |

Summary stats, for TWAP and volatility, is documented at `0x49eefafae944d07744d07cc72a5bf14728a6fb463c3eae5bca13552f5d455fd` on the computational-feeds page. The TWAP sample uses a different summary-stats address. Pin the address from the network being read, and do not hardcode a sample address into production config.

## Reading a spot price

Pair ids are the uppercased pair string encoded as felt252. Examples from the docs:

| Pair | Pair id | Decimals | Pragma risk |
| --- | --- | --- | --- |
| BTC/USD | `18669995996566340` | 8 | L |
| ETH/USD | `19514442401534788` | 8 | L |
| STRK/USD | `6004514686061859652` | 8 | L |
| USDC/USD | `6148332971638477636` | 6 | L |
| USDT/USD | `6148333044652921668` | 6 | L |
| WBTC/USD | `6287680677296296772` | 8 | M |
| DAI/USD | `19212080998863684` | 8 | M |

The call is `get_data_median(DataType::SpotEntry(asset_id))`, or `get_data(asset, AggregationMode::Median)`.

`get_data_median_for_sources` and `get_data_for_sources` restrict the median or mean to named sources, for example OKX and Binance. CircuitX uses that only as a diagnostic or a backup subset. The production index uses the full median, then applies its own quorum check, so a caller cannot quietly drop sources until one venue remains.

`get_data_with_USD_hop` builds a cross rate, such as BTC/ETH from BTC/USD and ETH/USD. Use it only when the market is actually quoted that way, and validate both legs.

Mean aggregation is available. CircuitX does not use the mean for margin or liquidation.

## The response

```text
PragmaPricesResponse {
  price                      // aggregation result, scaled by 10^decimals
  decimals
  last_updated_timestamp     // newest entry included in the aggregate
  num_sources_aggregated     // sources in the final answer
  expiration_timestamp       // futures only
}
```

`DataType` is `SpotEntry(pair)`, `FutureEntry(pair, expiry)`, or `GenericEntry(pair)`. CircuitX index reads use **spot** entries. Future entries are not the perp mark.

## The oracle always answers

Pragma does not reject a stale or empty feed. It returns the last aggregate, or zeros. Production reads must check the response. The quickstart’s three checks are the minimum:

1. **`price != 0`**. A pair with no source left returns `price = 0`, `num_sources_aggregated = 0`, and `last_updated_timestamp = 0`.
2. **`num_sources_aggregated >= MIN_SOURCES`**. CircuitX uses at least 3 for liquidation marks on listed majors. A result of 1 means the “median” is a single remaining value.
3. **Age against current time**. `last_updated_timestamp + max_age >= now`. Pragma does not do this.

Pragma’s aggregation only drops entries older than one hour **relative to the most recent entry of that pair**. A feed nobody publishes anymore keeps returning its last price, with `num_sources_aggregated` equal to 1 and an older timestamp, for as long as the contract exists. The age check is what rejects that.

Depreciating feeds, marked **D** on the assets page, are not used. A discontinued feed stays readable. After the last source stops, it returns the old price with one source. After the source is removed, it returns zeros. Both fail the checks above, but the pair should be disabled before that.

Also reject a response whose `decimals` do not match the configured pair.

## Risk tiers

From [Pragma risks](https://docs.pragma.build/starknet/risks):

| Tier | Meaning | CircuitX use |
| --- | --- | --- |
| **L** | Many publishers, diverse sources, high volume | Eligible for standard leverage after backtest |
| **M** | Sound feed, but liquidity is more concentrated or the asset is harder to value | Lower max leverage, longer confirmation, tighter OI cap |
| **H** | Thin, concentrated, or unstable market price | Not a default listing. If listed, lowest leverage and widest confirmation |
| **D** | Depreciating | Do not use |

Market risk Pragma calls out, and which CircuitX parameters absorb:

- Liquidity concentrated in few sources
- Few publishers
- High volatility
- Weak or inconsistent underlying sources

Pragma recommends backtesting on its history, a secondary source, circuit breakers, and monitoring. CircuitX does all four: historical parameter choice, backup or TWAP confirmation, halt on invalid marks, and the monitoring list in [04](./04-oracle-marks.md).

## Pairs CircuitX should not misuse

- **LST market rates** such as XSTRK/USD are high risk because few sources exist. Pragma says not to use the market rate in production until more sources exist. Use the conversion-rate feed if such collateral is ever accepted. Conversion-rate reads use `AggregationMode::ConversionRate`, or the `CONVERSION_*` pair with median.
- **WSTETH/USD** is computed off-chain from the wstETH/stETH conversion rate. It is not a plain market median.
- **SSTRK/USD, UNI/USD, KSTRK/USD, LUSD/USD**, and the future feeds, are no longer published. The contract still returns the last value. Do not read them.
- **FIXEDRESERVED/USD** is a fixed 1 dollar rate. It is not a market price and is not a collateral oracle.
- High-risk memecoin-style pairs, including those quoted in USDPLUS, are not liquidation feeds.

Assets page coverage is crypto. Stocks and TradFi markets do not get a Pragma pair unless Pragma lists that instrument. Until then they use their own session feed, with the same validation shape. Session clocks and gaps are in [14](./14-stocks-tradfi-sessions.md).

## TWAP

[TWAP](https://docs.pragma.build/starknet/advanced/twap) is a computational feed over checkpoints. Pragma sets a checkpoint every 5 minutes by default. `calculate_twap` takes the data type, median or mean aggregation, a start time, and a duration.

CircuitX uses median TWAP as a **confirmation** input:

- Compare the live median with TWAP over a short window.
- If they diverge beyond the market band, do not liquidate on the live median alone.
- Do not use TWAP as the displayed mark. It lags, which is useful against wicks and wrong as the only price in a fast trend.

A 5-minute checkpoint is coarse for perp liquidations. Confirmation uses the live median sequence CircuitX stores, and TWAP as the slower bound. If finer checkpoints are required, they have to be created through Pragma’s checkpoint path and then treated as part of the feed’s availability.

## Realized volatility

[Realized volatility](https://docs.pragma.build/starknet/advanced/volatility) uses the same checkpoints. `calculate_volatility` returns annualized volatility with 8 decimals. The sample window is one week (`604800` seconds), with at most 200 samples.

CircuitX may use this to raise maintenance margin or widen the confirmation band when recent volatility is high. It does not liquidate from the volatility number itself. A high reading means “require more confirmation and more margin,” not “the mark is wrong.”

## Raw entries and checkpoints

`get_data_entry` returns the latest raw point for one source and publisher. `get_data_entries` returns recent points across sources. These are for monitoring and incident review: which source moved, and whether publishers disagreed.

`get_latest_checkpoint` and `get_last_checkpoint_before` support replay. A disputed liquidation can be checked against the checkpoint history, together with the mark CircuitX committed.

## Adapter output

The oracle adapter turns a Pragma read into the record risk stores.

```text
FeedSample {
  market_id
  pair_id
  price
  decimals
  source_count
  updated_at
  read_at
  tier                 // L | M | H | D
  accepted             // passed every check
  reject_reason        // zero | quorum | stale | decimals | jump | divergence | status
}
```

Only an accepted sample may update the index. The mark then follows the confirmation rules in [04](./04-oracle-marks.md).

```text
read Pragma median
  → reject or accept
  → index
  → confirm jumps against later reads and TWAP
  → mark
  → risk, funding, bands
```

## Failure behavior

| Pragma result | Adapter result |
| --- | --- |
| Healthy median, enough sources, fresh | Accept |
| `price == 0` | Reject, mark invalid |
| Source count below minimum | Reject, mark invalid |
| Timestamp older than `max_age` | Reject, mark invalid |
| Jump beyond `max_jump` | Hold previous mark, start confirmation |
| Call fails or times out | Keep previous mark only until `max_age`, then mark invalid |
| Tier D or pair disabled | Do not read for risk |

While the mark is invalid, new risk stops and liquidations pause. See [04](./04-oracle-marks.md) and [05](./05-risk-margin.md).

## What CircuitX does not delegate to Pragma

- Freshness against the current clock
- The minimum source count for this venue’s risk
- Jump confirmation and mark smoothing
- Collateral haircuts and depeg halts
- The decision to liquidate
- Stock and TradFi session prices that Pragma does not list

Pragma supplies a transparent median and the fields needed to judge it. CircuitX decides whether that median is allowed to move margin.
