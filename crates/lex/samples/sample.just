# The recipes of a small web service, which `just` lists by default.
set dotenv-load
set shell := ["bash", "-euo", "pipefail", "-c"]

import? 'local.just'
mod docs 'docs/mod.just'

version := `git describe --tags --always`
image := env('REGISTRY', 'localhost:5000') / 'shop' + ':' + version
profile := if env('CI', '') == 'true' { 'release' } else { 'dev' }
export RUST_LOG := "info,shop=\"debug\""

banner := '''
    shop: built by just
    it's {{ not }} a recipe:
'''

# Lists the recipes.
default:
    @just --list

# Builds the service.
[group('build')]
build target='all' *flags: generate
    cargo build --profile {{ profile }} {{ flags }}
    echo "Built {{ target }} at {{ version }}"

[private]
@generate:
    # The schema comes before the code that reads it.
    ./scripts/schema > {{ quote(justfile_directory() / 'schema.json') }}

[group('test'), confirm("Reset the database?")]
test $DATABASE_URL="postgres://localhost/test" +filters="unit": build (migrate DATABASE_URL 'up')
    cargo nextest run {{ filters }}

migrate url direction:
    sqlx migrate {{ direction }} --database-url {{ url }}

# Counts the orders of each day.
report days="7": && clean
    #!/usr/bin/env python3
    from collections import Counter
    rows = open("orders.csv").read().splitlines()
    print(Counter(rows).most_common({{ days }}))
    print("{{{{ braces }}")

clean:
    rm -rf target

alias b := build
alias t := test
