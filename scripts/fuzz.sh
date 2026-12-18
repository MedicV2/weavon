#!/bin/sh
# Builds one fuzz target of a crate and runs it for a fixed time.
#
# Usage: scripts/fuzz.sh [--corpus-dir DIR] CRATE_DIR TARGET [SECONDS]
# Example: scripts/fuzz.sh crates/weavon-ast json_read 900
#
# Without --corpus-dir or WEAVON_FUZZ_CORPUS_DIR, the corpus stays in memory
# and the files in CRATE_DIR/fuzz/seeds/TARGET/ are the start inputs. With a
# persistent corpus directory, newly discovered inputs are merged back with
# libFuzzer -merge=1 after a clean run. A crash input is saved in
# WEAVON_FUZZ_ARTIFACT_DIR or CRATE_DIR/fuzz/artifacts/TARGET/.
# The input length limit of TARGET is in scripts/fuzz-max-len.tsv. A target
# that has no row there runs with the default limit of libFuzzer.
# The script needs cargo-fuzz and a nightly toolchain. FUZZ_TOOLCHAIN names the
# toolchain, for example nightly-2026-11-08. The default is nightly.
set -eu
script_dir="$(cd "$(dirname "$0")" && pwd)"

abs_path() {
  case "$1" in
    /*) printf '%s\n' "$1" ;;
    *) printf '%s/%s\n' "$(pwd)" "$1" ;;
  esac
}

corpus_dir="${WEAVON_FUZZ_CORPUS_DIR:-}"
pos_count=0
crate_dir=""
target=""
seconds=""

while [ "$#" -gt 0 ]; do
  case "$1" in
    --corpus-dir)
      shift
      if [ "$#" -eq 0 ] || [ -z "$1" ]; then
        printf 'scripts/fuzz.sh: --corpus-dir requires a directory\n' >&2
        exit 2
      fi
      corpus_dir="$1"
      shift
      ;;
    --corpus-dir=*)
      corpus_dir="${1#--corpus-dir=}"
      if [ -z "$corpus_dir" ]; then
        printf 'scripts/fuzz.sh: --corpus-dir requires a directory\n' >&2
        exit 2
      fi
      shift
      ;;
    --)
      shift
      break
      ;;
    -*)
      printf 'scripts/fuzz.sh: unknown option: %s\n' "$1" >&2
      exit 2
      ;;
    *)
      pos_count=$((pos_count + 1))
      case "$pos_count" in
        1) crate_dir="$1" ;;
        2) target="$1" ;;
        3) seconds="$1" ;;
        *)
          printf 'scripts/fuzz.sh: unexpected argument: %s\n' "$1" >&2
          exit 2
          ;;
      esac
      shift
      ;;
  esac
done

while [ "$#" -gt 0 ]; do
  pos_count=$((pos_count + 1))
  case "$pos_count" in
    1) crate_dir="$1" ;;
    2) target="$1" ;;
    3) seconds="$1" ;;
    *)
      printf 'scripts/fuzz.sh: unexpected argument: %s\n' "$1" >&2
      exit 2
      ;;
  esac
  shift
done

if [ -z "$crate_dir" ] || [ -z "$target" ]; then
  printf 'Usage: scripts/fuzz.sh [--corpus-dir DIR] CRATE_DIR TARGET [SECONDS]\n' >&2
  exit 2
fi
seconds="${seconds:-900}"
toolchain="${FUZZ_TOOLCHAIN:-nightly}"
rss_limit_mb="${WEAVON_FUZZ_RSS_LIMIT_MB:-2048}"
max_len="$(awk -F '\t' -v target="$target" '$1 == target { print $2 }' "$script_dir/fuzz-max-len.tsv")"

target_dir=""
if [ -n "${CARGO_TARGET_DIR:-}" ]; then
  target_dir="$(abs_path "$CARGO_TARGET_DIR")"
fi

if [ -n "$corpus_dir" ]; then
  corpus_dir="$(abs_path "$corpus_dir")"
  while [ "$corpus_dir" != "/" ] && [ "${corpus_dir%/}" != "$corpus_dir" ]; do
    corpus_dir="${corpus_dir%/}"
  done
fi

artifact_dir=""
if [ -n "${WEAVON_FUZZ_ARTIFACT_DIR:-}" ]; then
  artifact_dir="$(abs_path "$WEAVON_FUZZ_ARTIFACT_DIR")"
fi

cd "$crate_dir"

cargo +"$toolchain" fuzz build "$target"
triple="$(rustc +"$toolchain" -vV | sed -n 's/^host: //p')"
if [ -n "$target_dir" ]; then
  binary="$target_dir/$triple/release/$target"
else
  binary="fuzz/target/$triple/release/$target"
fi

if [ -z "$artifact_dir" ]; then
  artifact_dir="fuzz/artifacts/$target"
fi
mkdir -p "$artifact_dir"

if [ -z "$corpus_dir" ]; then
  seeds=""
  if [ -d "fuzz/seeds/$target" ]; then
    seeds="$(find "fuzz/seeds/$target" -type f ! -name '._*' | sort | paste -sd, -)"
  fi

  set -- "-max_total_time=$seconds" "-artifact_prefix=$artifact_dir/" \
    "-rss_limit_mb=$rss_limit_mb" -timeout=25 -print_final_stats=1
  if [ -n "$max_len" ]; then
    set -- "$@" "-max_len=$max_len"
  fi
  if [ -n "$seeds" ]; then
    set -- "$@" "-seed_inputs=$seeds"
  fi
  exec "$binary" "$@"
fi

mkdir -p "$corpus_dir"
work_dir="$(mktemp -d "${corpus_dir}.work.XXXXXX")"
merge_dir=""
seed_dir=""
old_dir=""
cleanup() {
  rm -rf "$work_dir" "$merge_dir" "$seed_dir" "$old_dir"
}
trap cleanup EXIT INT TERM

if [ -d "fuzz/seeds/$target" ]; then
  seed_dir="$(mktemp -d "${corpus_dir}.seeds.XXXXXX")"
  find "fuzz/seeds/$target" -type f ! -name '._*' | while IFS= read -r seed_file; do
    cp "$seed_file" "$seed_dir/"
  done
fi

set -- "-max_total_time=$seconds" "-artifact_prefix=$artifact_dir/" \
  "-rss_limit_mb=$rss_limit_mb" -timeout=25 -print_final_stats=1
if [ -n "$max_len" ]; then
  set -- "$@" "-max_len=$max_len"
fi
set -- "$@" "$work_dir" "$corpus_dir"
if [ -n "$seed_dir" ]; then
  set -- "$@" "$seed_dir"
fi

status=0
"$binary" "$@" || status=$?
if [ "$status" -ne 0 ]; then
  exit "$status"
fi

merge_dir="$(mktemp -d "${corpus_dir}.merge.XXXXXX")"
set -- -merge=1 "-rss_limit_mb=$rss_limit_mb" -timeout=25
if [ -n "$max_len" ]; then
  set -- "$@" "-max_len=$max_len"
fi
set -- "$@" "$merge_dir" "$corpus_dir" "$work_dir"
if [ -n "$seed_dir" ]; then
  set -- "$@" "$seed_dir"
fi

"$binary" "$@"

old_dir="${corpus_dir}.old.$$"
rm -rf "$old_dir"
mv "$corpus_dir" "$old_dir"
if mv "$merge_dir" "$corpus_dir"; then
  merge_dir=""
  rm -rf "$old_dir"
  old_dir=""
else
  mv "$old_dir" "$corpus_dir" || true
  old_dir=""
  exit 1
fi
