#!/usr/bin/env sh
# Builds the Bukkit bridge (bridge/target/composter-bridge.jar + bridge/target/libs/)
# and optionally the test plugin on Linux / macOS.
set -eu

BRIDGE_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
ROOT_DIR="$(dirname -- "$BRIDGE_DIR")"

SKIP_TEST_PLUGIN=0
SKIP_TESTS=0
CLEAN=0

for arg in "$@"; do
  case "$arg" in
    --skip-test-plugin) SKIP_TEST_PLUGIN=1 ;;
    --skip-tests) SKIP_TESTS=1 ;;
    --clean) CLEAN=1 ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 2
      ;;
  esac
done

if [ -d "$ROOT_DIR/.tools/jdk-25/bin" ]; then
  export JAVA_HOME="$ROOT_DIR/.tools/jdk-25"
elif [ -z "${JAVA_HOME:-}" ]; then
  echo "JDK 25 not found: set JAVA_HOME or install it under .tools/jdk-25" >&2
  exit 1
fi

if [ ! -x "$JAVA_HOME/bin/javac" ]; then
  echo "javac not found at $JAVA_HOME/bin/javac" >&2
  exit 1
fi

if [ -x "$ROOT_DIR/.tools/maven/bin/mvn" ]; then
  MVN="$ROOT_DIR/.tools/maven/bin/mvn"
elif command -v mvn >/dev/null 2>&1; then
  MVN="$(command -v mvn)"
else
  echo "Maven (mvn) not found on PATH or under .tools/maven" >&2
  exit 1
fi

export JAVA_TOOL_OPTIONS="-Duser.language=en -Duser.country=US -Dfile.encoding=UTF-8 -Dstdout.encoding=UTF-8 -Dstderr.encoding=UTF-8"

GOALS="package"
if [ "$CLEAN" -eq 1 ]; then
  GOALS="clean package"
fi

EXTRA=""
if [ "$SKIP_TESTS" -eq 1 ]; then
  EXTRA="-DskipTests"
fi

# shellcheck disable=SC2086
"$MVN" -B -q -f "$BRIDGE_DIR/pom.xml" $GOALS $EXTRA
echo "Built $BRIDGE_DIR/target/composter-bridge.jar and $BRIDGE_DIR/target/libs"

if [ "$SKIP_TEST_PLUGIN" -eq 0 ]; then
  # shellcheck disable=SC2086
  "$MVN" -B -q -f "$BRIDGE_DIR/test-plugin/pom.xml" $GOALS $EXTRA
  echo "Built $BRIDGE_DIR/test-plugin/target/composter-test-plugin.jar"
fi
