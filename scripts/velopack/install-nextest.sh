#!/usr/bin/env bash
set -euo pipefail
tools_dir="${1:?usage: install-nextest.sh <tools-dir>}"
nextest_version=0.9.154
case "$(uname -s)" in
  Darwin) nextest_asset=universal-apple-darwin; nextest_sha256=0418664e66de28e13d9e2cf8c3e0db947b2f59c6d5133c593538aef4e23f4ca8; sha256_check=(shasum -a 256 -c -) ;;
  Linux)
    sha256_check=(sha256sum -c -)
    case "$(uname -m)" in
      x86_64) nextest_asset=x86_64-unknown-linux-gnu; nextest_sha256=4168dffaa1d41dd9490c7027e4f59fe654d0a139cebcc96bf418d42c7c4b0e31 ;;
      aarch64) nextest_asset=aarch64-unknown-linux-gnu; nextest_sha256=991bd6d0abb41769429936b95e3ae3f925e61a6098cc205d73aca3b1bffabe80 ;;
      *) echo "Unsupported CPU for cargo-nextest: $(uname -m)" >&2; exit 1 ;;
    esac ;;
  *) echo "Unsupported OS for cargo-nextest: $(uname -s)" >&2; exit 1 ;;
esac
mkdir -p "$tools_dir/nextest"
curl -fsSL "https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-$nextest_version/cargo-nextest-$nextest_version-$nextest_asset.tar.gz" -o "$tools_dir/nextest.tar.gz"
printf '%s  %s\n' "$nextest_sha256" "$tools_dir/nextest.tar.gz" | "${sha256_check[@]}"
tar -xzf "$tools_dir/nextest.tar.gz" -C "$tools_dir/nextest"
