#!/usr/bin/env bash
# Build the latest linux-trainsim commit, launch it, and send the run log
# back to GitHub so Buffy can read it.
#
# Usage:
#   bash tools/test_run.sh                 build the latest site-checks and launch
#   bash tools/test_run.sh --no-build      launch the build already in the test folder
#   bash tools/test_run.sh -- -h           anything after -- goes to the sim
#
# Folders:
#   ~/linux-trainsim-test                     the clone and build (separate from your own checkout)
#   ~/.local/share/linux-trainsim-test-logs   local copies of every run log
#
# Each run is pushed to branch test-logs as logs/latest.log.
#
# Settings (env vars):
#   TS_DIR=...         build folder   (default ~/linux-trainsim-test)
#   TS_BRANCH=...      branch to test (default site-checks)
#   TS_REPO_URL=...    clone URL      (default https://github.com/hop272/linux-trainsim-.git)
#   TS_NO_PUSH=1       keep the log local, do not push

set -uo pipefail

REPO_URL="${TS_REPO_URL:-https://github.com/hop272/linux-trainsim-.git}"
BRANCH="${TS_BRANCH:-site-checks}"
LOG_BRANCH="${TS_LOG_BRANCH:-test-logs}"
BUILD_DIR="${TS_DIR:-$HOME/linux-trainsim-test}"
LOGS_DIR="${TS_LOGS_DIR:-$HOME/.local/share/linux-trainsim-test-logs}"
DO_BUILD=1

while [ $# -gt 0 ]; do
  case "$1" in
    --no-build) DO_BUILD=0; shift ;;
    --) shift; break ;;
    -h|--help) sed -n '2,25p' "$0"; exit 0 ;;
    *) break ;;
  esac
done
SIM_ARGS=("$@")

# 1. Get the latest commit of the test branch into its own folder.
if [ ! -d "$BUILD_DIR/.git" ]; then
  echo "cloning the repo into $BUILD_DIR ..."
  git clone "$REPO_URL" "$BUILD_DIR" || { echo "clone failed"; exit 1; }
fi
git -C "$BUILD_DIR" fetch --prune origin "$BRANCH" || { echo "fetch failed"; exit 1; }
COMMIT=$(git -C "$BUILD_DIR" rev-parse "origin/$BRANCH")
git -C "$BUILD_DIR" checkout -q -B "$BRANCH" "$COMMIT" || { echo "checkout failed"; exit 1; }
echo "testing $BRANCH at ${COMMIT:0:7}"

# 2. Build it.
if [ "$DO_BUILD" = 1 ]; then
  echo "building (this can take a few minutes the first time) ..."
  ( cd "$BUILD_DIR" && cargo build --release ) || { echo "build failed"; exit 1; }
fi

# 3. Launch and keep everything it prints.
mkdir -p "$LOGS_DIR"
STAMP=$(date +%Y%m%d-%H%M%S)
LOG="$LOGS_DIR/run-$STAMP-${COMMIT:0:7}.log"
{
  echo "linux-trainsim test run"
  echo "commit: $COMMIT"
  echo "branch: $BRANCH"
  echo "time: $(date -Is)"
  echo "host: $(uname -srm)"
  echo "args: ${SIM_ARGS[*]:-none}"
  echo "---"
} > "$LOG"

echo "launching. log is at $LOG"
( cd "$BUILD_DIR" && ./target/release/linux-trainsim "${SIM_ARGS[@]}" 2>&1 ) | tee -a "$LOG"
CODE=${PIPESTATUS[0]}
{
  echo "---"
  echo "exit code: $CODE"
} >> "$LOG"
echo "sim exited with code $CODE"

# 4. Send the log to the test-logs branch.
if [ "${TS_NO_PUSH:-0}" = 1 ]; then
  echo "log kept local: $LOG"
  exit "$CODE"
fi

SEND_DIR="$LOGS_DIR/repo"
SENT=0
if [ ! -d "$SEND_DIR/.git" ]; then
  git clone -q --single-branch --branch "$LOG_BRANCH" --depth 1 "$REPO_URL" "$SEND_DIR" && SENT=1
else
  SENT=1
fi
if [ "$SENT" = 1 ]; then
  git -C "$SEND_DIR" fetch -q --depth 1 origin "$LOG_BRANCH" && \
  git -C "$SEND_DIR" reset -q --hard "origin/$LOG_BRANCH" && \
  mkdir -p "$SEND_DIR/logs" && \
  cp "$LOG" "$SEND_DIR/logs/latest.log" && \
  git -C "$SEND_DIR" add logs/latest.log && \
  git -C "$SEND_DIR" commit -q -m "Test run log on ${COMMIT:0:7}" && \
  git -C "$SEND_DIR" push -q origin "$LOG_BRANCH" && SENT=2
fi
if [ "$SENT" = 2 ]; then
  echo "log sent to branch $LOG_BRANCH as logs/latest.log"
else
  echo "could not push the log to GitHub. it is saved at $LOG"
fi
exit "$CODE"
