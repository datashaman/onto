# Listings

Run `onto demo` from any directory for an isolated tour. To replay the
[recording](demo.cast), run `asciinema play examples/listings/demo.cast` from the repository root.

The browser exercises each start in a fresh directory with synthetic CSVs.
The [CLI walkthrough](#correct-a-listing-price) uses this repository's Parquet and JSON files.
For each exercise, use [Onto](../../README.md#installation) on your PATH and keep the
[local server private](../../docs/agents.md#token-and-session-safety).

## Explore a local project

This walkthrough uses the v0.15.0 explorer.
Start in an empty directory. The starter writes two synthetic CSVs, a linked
ontology, policy tests and a `.gitignore`. It refuses to overwrite anything.

```sh
mkdir onto-starter && cd onto-starter
unset ONTO_DIR DATABASE_URL
onto init
onto serve --local
```

Open the printed **Explorer** URL. Open the private file named in the
printed `cat` command and paste its contents into **Access token**.
Connect and **Listing** opens on **Records**. Search for `120000` and press
Enter. Open key **1** and follow **Agent 7 · Ana Pop**. The phone stays
hidden even with a justification. Under **Incoming**, choose **Listing → agent**.
Both listings belong to Ana. Open Listing 2 to see its price of `150000`.
Use **Back** to return through the related rows, Ana and Listing 1 to the
filtered results. **Clear** restores both listings.

- **Records** shows ten rows per page. Search and filter apply across the
  displayed columns on all pages. Select a column heading to sort. CSV
  values sort as text. A hidden or protected key leaves the preview read-only
  without links to individual records.
- **By key** opens a known record. Use **View JSON** for the raw response.
  Supply a justification for a single read when required.
- **Graph** lets you follow **Listing.agent → Agent** under **Outgoing**,
  then follow the same link back under **Incoming**. Select a node to browse records.
- **SQL query** lets you run a custom read. Try this example

```sql
SELECT listing_id, price FROM listing ORDER BY listing_id LIMIT 2
```

Stop the server with Ctrl-C. Start the next exercise in a separate directory.
Agents with the token can run advertised actions directly, bypassing browser confirmation.

## Preview and save a local correction

Use v0.12.0 in a new empty directory. The playground creates 12 synthetic
listings, three agents and one permitted action. Your existing projects stay unchanged.

```sh
mkdir onto-playground && cd onto-playground
unset ONTO_DIR DATABASE_URL
onto init --playground
onto test
onto serve --local
```

1. Connect to the printed Explorer URL using the private token file. Open Listing **1** and select **CorrectPrice**.
2. Enter `-1` and a reason, then choose **Preview**. The positive-price check fails. No edit is saved.
3. Enter `125000` and preview again. Check the change from `120000` to `125000`, both rule results and your reason.
4. Choose **Confirm price change** once. The receipt identifies the saved edit. Check the updated listing and use **Back** to return to the refreshed records.

The CSV stores prices as text. The playground accepts decimal digits representing
a whole number from 1 through 99999999. Onto stores corrections in the edit
log and leaves the CSV untouched. Verify the receipt from the same directory
with `onto history Listing 1`.

A preview lasts five minutes in the current session. Changing the draft or
starting another preview requires a new review. If the record changes, reread
it and preview again. If a reply is lost, check history before repeating an
edit. If a receipt is visible but the record failed to refresh, **Retry** only
repeats the read.

## Compare and undo a correction

Use v0.13.0 in a fresh directory. Capture the starting price before editing.

```sh
unset ONTO_DIR DATABASE_URL
onto init --playground
A=$(onto snapshot create)
onto serve --local
```

Open Listing **1** and confirm **CorrectPrice** twice, first to `125000` and
then to `130000`. Copy the full version from each receipt. In **Timeline**,
compare the snapshot and latest correction. Select the middle version to see
`125000` and follow the agent link. Return to **Current**, open **Timeline** again,
choose **Undo**, enter a reason and confirm the restoration to `125000`.

Stop the server with Ctrl-C. In the same shell, set `B` and `C` to the two
correction handles you copied. The final command shows three edits.

```sh
onto get local Listing 1 --at "$B"
onto query local "SELECT listing_id, price FROM listing ORDER BY listing_id" --at "$C"
onto changes local Listing 1 --from "$A" --to "$C"
onto history Listing 1
```

For downstream impact, use the repository project below. Capture a snapshot before
correcting the price and compare it with the edit version using
`onto changes listing-maintenance Listing 1 --from "$baseline" --to "$version" --impact`.
On fresh data, StreetStats for street 10 changes from 330000 to 335000 in total price.
The listing count stays the same.

## Correct a listing price

Imagine you run a property marketplace. A seller reports a pricing error. Your maintenance
team needs to check comparable listings and correct the price. Your outreach team needs
the agent's phone number to confirm the change.

The [demo ontology](ontology.yaml) points directly at local Parquet listings and streets
and a JSON file of agents. It links each listing to its street and agent by ID. To use
your own files, change the sources and map your columns in the ontology. The same
[source formats](../../docs/reference.md#sources) work on S3.

From the repository root, run the following commands. Local edits persist in
`examples/listings/.onto/edits.sqlite`. To run just the tests from the root,
use `ONTO_DIR=examples/listings onto test`.

```sh
unset ONTO_DIR DATABASE_URL
cd examples/listings
onto explain listing-maintenance Agent.phone
onto test
```

Inspect the [policy tests](onto.tests.yaml) to see which outcomes the project checks.

### Choose a purpose

The CLI takes a purpose on each command. For an AI agent, the operator fixes the purpose
when starting the [MCP server](../../docs/agents.md#agents-mcp). The demo grants these permissions:

| Operation | `owner` | `listing-maintenance` | `agent-outreach` |
|---|---|---|---|
| Read listings and street statistics | Yes | Yes | No |
| Read agent names | Yes | Yes | Yes |
| Read phone numbers | With justification | No | With justification |
| Correct a price | No | Yes | No |

### Check the listing

Run these commands from `examples/listings/` after the setup above. The first follows the
listing's links and returns the street and agent alongside the listing. The second compares
prices per square metre on the same street.

```sh
onto get listing-maintenance Listing 1
onto query listing-maintenance "
  SELECT listing_id, price, area_m2, round(CAST(price AS DOUBLE) / area_m2) AS price_per_m2
  FROM listing
  WHERE street_id = (SELECT street_id FROM listing WHERE listing_id = 1)
  ORDER BY listing_id"
```

### Confirm and record the correction

The maintenance result omits the phone number. Outreach can look up agent 100 with a
justification. Once the price is confirmed, maintenance can record the correction.

```sh
onto get agent-outreach Agent 100 "Confirm the asking price for listing 1"
onto act listing-maintenance CorrectPrice 1 '{"price": 125000}' "Agent confirmed the asking price"
onto get listing-maintenance Listing 1
onto query owner "SELECT * FROM streetstats"
```

`CorrectPrice` accepts only a price greater than zero and below 100,000,000. The final
two reads show the effect. With a fresh demo database, listing 1 goes from 120000 to
125000 and the total for Strada Lipscani rises from 330000 to 335000. The original
Parquet files stay unchanged.

### Share statistics and review activity

`StreetStats` is a read-only object computed from listings and streets. To give managers
access to the totals alone, add `management: { reads: [StreetStats.*] }` under `purposes`
and run `onto query management "SELECT * FROM streetstats"`.

| Record | What to check |
|---|---|
| `onto history Listing 1` | Who changed the price, when, why, and the previous and new values |
| Local `audit.log` | Who accessed `Agent.phone` and their justification |
| Optional OpenLineage events | Which objects a query, derivation or action read or produced |

## Connect Claude Code

To serve this project in the browser from the repository root, run
`ONTO_DIR=examples/listings onto serve --local listing-maintenance`.
For stdio with a [local build](../../docs/development.md), replace `/path/to/onto`
with the absolute path to this repository.

```sh
claude mcp add onto-listings \
  -e ONTO_DIR=/path/to/onto/examples/listings \
  -- /path/to/onto/target/debug/onto mcp listing-maintenance
```

With `listing-maintenance` over stdio, the agent can use these four tools:

| Tool | Example request |
|---|---|
| `describe` | “Which fields and actions can I use?” |
| `query` | “Compare listing 1's price per square metre with other listings on its street.” |
| `get` | “Show me listing 1 and its agent.” |
| `act_CorrectPrice` | “Set listing 1's price to 125000. The agent confirmed the asking price.” |
