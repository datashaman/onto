# Onto examples

## Listings

Run `onto demo` from any directory for an isolated walkthrough. To explore the [ontology](listings/ontology.yaml) and [policy tests](listings/onto.tests.yaml) directly, start at the repository root with `onto` on your PATH.

```sh
cd examples/listings
onto test
onto get listing-maintenance Listing 1
onto query owner "SELECT * FROM streetstats"
```

From the root you can also run `ONTO_DIR=examples/listings onto test`. With `DATABASE_URL` unset, local edits persist in `examples/listings/.onto/edits.sqlite`. The source files stay unchanged. Replay the [recording](listings/demo.cast) with `asciinema play demo.cast` from the listings directory.

## Refunds

Run `onto demo --interactive` to simulate a refund offline. The [refund ontology](refunds/ontology.yaml) defines the permissions and review rule. To use a separate Stripe test account, follow the [sandbox setup](../docs/specs/execution.md#configure-a-sandbox).

## GitHub policy review

Follow the [policy review instructions](../README.md#review-policy-changes) to fill in the commit and checksum in the [workflow template](github/policy-review.yml) before copying it into a consumer repository.
