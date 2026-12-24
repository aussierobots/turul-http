#!/usr/bin/env bash
# Verifies the publishable crates as a consumer would get them: packages them against turul-rt's packages, unpacks all
# of them beside each other, builds and runs their tests there, and builds applications that depend on the unpacked
# crates through their public API alone. Nothing is published and, once dependencies are fetched, nothing is downloaded.
#
# Usage: check-package.sh [OUT]
#   OUT (default: <target>/package-check) is removed and rewritten. turul-rt is packaged by its own script, from a clone
#   of ../turul-rt at the commit in ci/turul-rt.rev, so nothing is read from a working tree but this one.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
target="${CARGO_TARGET_DIR:-$root/target}"
out="${1:-$target/package-check}"
# In publishing order: each depends only on those before it.
publishable=(turul-http turul-sse)
unset TURUL_BACKEND

# A new crate has to say whether it is published.
present=$(for d in crates/*/; do basename "$d"; done | sort)
if [[ "$(printf '%s\n' "${publishable[@]}" | sort)" != "$present" ]]; then
  echo "FAIL: crates/ and the list in $0 differ: $present"
  exit 1
fi

cargo fetch --quiet --locked
rm -rf "$out"
mkdir -p "$out/crates" "$out/source" "$out/app/src" "$out/sse-app/src"

echo "== the runtime's packages"
# Built apart for each revision: unpacked files keep their packed times, so another revision's build would pass for theirs.
git clone --quiet --no-checkout "$root/../turul-rt" "$out/turul-rt"
git -C "$out/turul-rt" checkout --quiet "$(cat ci/turul-rt.rev)"
CARGO_TARGET_DIR="$target/package-check-runtime/$(cat ci/turul-rt.rev)" "$out/turul-rt/scripts/check-package.sh" "$out/runtime" >"$out/runtime.log" 2>&1 ||
  { tail -20 "$out/runtime.log"; echo "FAIL: turul-rt did not package"; exit 1; }
# Each unpacked runtime package, as a patch entry relative to $out/crates.
runtime_patch=""
for dir in "$out/runtime/crates"/*/; do
  name=$(sed -n 's/^name = "\(.*\)"/\1/p' "$dir/Cargo.toml" | head -1)
  cp -R "$dir" "$out/crates/$(basename "$dir")"
  runtime_patch+="$name = { path = \"$(basename "$dir")\" }"$'\n'
done

# Cargo would resolve a package's lock file against crates.io, where the runtime is not: no lock file is packed, and the
# unpacked packages are built below instead. Cargo resolves packages against each other only when they may be published, which in the repository none may: package
# a copy that lets these be, whose workspace is the publishable crates and whose runtime comes from the packages.
git ls-files -co --exclude-standard -z -- Cargo.toml Cargo.lock LICENSE-MIT LICENSE-APACHE crates |
  tar --null -cf - -T - | tar -xf - -C "$out/source"
for crate in "${publishable[@]}"; do
  grep -v '^publish = false$' "crates/$crate/Cargo.toml" >"$out/source/crates/$crate/Cargo.toml"
done
{
  awk '/^members = \[/ { print "members = [\"crates/turul-http\", \"crates/turul-sse\"]"; skip = 1 }
       skip { if (/^\]/) skip = 0; next }
       { gsub(/path = "\.\.\/turul-rt\/[^"]*", /, ""); print }' Cargo.toml
  printf '\n[patch.crates-io]\n'
  printf '%s' "$runtime_patch" | sed 's|path = "|path = "../crates/|'
} >"$out/source/Cargo.toml"

flags=()
for crate in "${publishable[@]}"; do flags+=(-p "$crate"); done
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
(cd "$out/source" && CARGO_TARGET_DIR="$target/package-check-package" cargo package --offline --allow-dirty --quiet --no-verify --exclude-lockfile "${flags[@]}")

patch="[patch.crates-io]"$'\n'"$runtime_patch"
for crate in "${publishable[@]}"; do
  tar -xzf "$target/package-check-package/package/$crate-$version.crate" -C "$out/crates"
  unpacked="$out/crates/$crate-$version"
  for needed in LICENSE-MIT LICENSE-APACHE README.md; do
    [[ -s "$unpacked/$needed" ]] || { echo "FAIL: $crate is packaged without $needed"; exit 1; }
  done
  if grep -nE '\]\(\.\.?/' "$unpacked/README.md"; then
    echo "FAIL: $crate's README links out of its package"
    exit 1
  fi
  for field in description license repository readme keywords categories rust-version; do
    grep -qE "^$field *=" "$unpacked/Cargo.toml" || { echo "FAIL: $crate's manifest has no $field"; exit 1; }
  done
  patch+="$crate = { path = \"$crate-$version\" }"$'\n'
done
members=$(cd "$out/crates" && for d in */; do printf '"%s", ' "${d%/}"; done)
# The tests run are this repository's: turul-rt's script has run its own.
printf '[workspace]\nresolver = "3"\nmembers = [%s]\n\n%s' "$members" "$patch" >"$out/crates/Cargo.toml"
cp Cargo.lock "$out/crates/Cargo.lock"

export CARGO_TARGET_DIR="$target/package-check-build"
echo "== the tests of each package, beside the other packages only"
(cd "$out/crates" && cargo test --offline --quiet "${flags[@]}" --all-features)

outside=$(echo "$patch" | sed 's|path = "|path = "../crates/|')
echo "== an application on the packaged public API: preludes, macros, HTTP and server-sent events"
cat >"$out/app/Cargo.toml" <<APP
[package]
name = "downstream-app"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
turul-rt = { version = "$version", default-features = false }
turul-http = { version = "$version", features = ["hyper"] }
turul-sse = { version = "$version", features = ["stream"] }

[features]
native = ["turul-rt/native"]
tokio = ["turul-rt/tokio"]

[workspace]

$outside
APP
cat >"$out/app/src/main.rs" <<'APP'
use turul_http::hyper::{Client, Server};
use turul_http::prelude::*;
use turul_rt::prelude::*;
use turul_sse::{Event, EventStream, StreamConfig};

async fn serve(_: Request<Body>, cx: HttpRequestContext) -> Response<Body> {
    let (sender, body) = EventStream::channel(StreamConfig::default(), cx.shutdown());
    cx.spawn(async move {
        let _ = sender
            .send(&Event {
                data: "hello".into(),
                ..Event::default()
            })
            .await;
    });
    Response::new(body)
}

#[turul_rt::main(worker_threads = 2)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
    let server = Server::builder().listener(listener).handler(serve).build()?;
    let client = Client::builder()
        .connector(TcpConnector::new(Net::current()?))
        .build()?;
    let uri: Uri = format!("http://{}/", server.local_addr()).parse()?;
    let request = Request::builder().uri(uri).body(Body::empty())?;
    let response = client.send(request, SendOptions::default()).await?;
    let body = response.into_body().collect(1024).await?;
    assert_eq!(&body[..], b"data: hello\n\n");
    server.shutdown(Duration::from_secs(1)).await;
    println!("served");
    Ok(())
}
APP
cp Cargo.lock "$out/app/Cargo.lock"
(
  cd "$out/app"
  cargo run --offline --quiet --features native
  TURUL_BACKEND=tokio cargo run --offline --quiet --features tokio
  TURUL_BACKEND=tokio cargo run --offline --quiet --features native,tokio
  cargo run --offline --quiet --features native,tokio
)

echo "== server-sent events alone, with no runtime"
cat >"$out/sse-app/Cargo.toml" <<APP
[package]
name = "sse-app"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
turul-sse = "$version"

[workspace]

$outside
APP
cat >"$out/sse-app/src/main.rs" <<'APP'
use turul_sse::{Decoder, Event, Item};

fn main() {
    let event = Event {
        data: "hello".into(),
        ..Event::default()
    };
    let encoded = event.encode(1024).expect("it fits");
    let items = Decoder::new().push(encoded).expect("it decodes");
    assert!(matches!(&items[..], [Item::Event(read)] if read.data == "hello"));
}
APP
cp Cargo.lock "$out/sse-app/Cargo.lock"
(
  cd "$out/sse-app"
  cargo run --offline --quiet
  tree=$(cargo tree --offline -e normal --prefix none)
  if echo "$tree" | grep -E '^(turul-rt|turul-http|tokio|hyper)'; then
    echo "FAIL: server-sent events alone bring in a runtime or a transport"
    exit 1
  fi
)
echo "PASS: ${#publishable[@]} packages"
