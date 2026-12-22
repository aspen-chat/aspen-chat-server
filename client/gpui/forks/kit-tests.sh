#!/usr/bin/env bash
# gpui-component's unit tests, with the gpui-base and gpui-component forks' sources laid over a
# checkout of the gpui-kit both were imported from. The tests read assets, themes, and fixtures from
# elsewhere in that repository, so they do not compile inside `forks/` as the other forks' do.
#
#     client/gpui/forks/kit-tests.sh [test filter or libtest option…]
#
# The checkout is `$ASPEN_GPUI_KIT_DIR`, or `client/gpui/target/gpui-kit` without it; where it does
# not exist it is fetched there, at the commit `gpui-kit.commit` names and nothing else, and one at
# any other commit is refused. The forks' sources replace the checkout's on every run. It builds
# with the client's toolchain (`client/gpui/rust-toolchain.toml`), and the forks the client patches
# GPUI with replace the checkout's own.
set -euo pipefail

forks=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
client=$(dirname "$forks")
commit=$(<"$forks/gpui-kit.commit")
kit=${ASPEN_GPUI_KIT_DIR:-$client/target/gpui-kit}

if [ ! -e "$kit" ]; then
  git init -q "$kit"
  git -C "$kit" fetch -q --depth 1 https://github.com/longbridge/gpui-kit.git "$commit"
  git -C "$kit" checkout -q --detach FETCH_HEAD
fi
held=$(git -C "$kit" rev-parse HEAD)
if [ "$held" != "$commit" ]; then
  echo "$kit holds gpui-kit $held, not $commit (forks/gpui-kit.commit)" >&2
  exit 1
fi

rsync -rlD --checksum --delete "$forks/gpui-base/src/" "$kit/crates/base/src/"
rsync -rlD --checksum --delete "$forks/gpui-component/src/" "$kit/crates/component/src/"
cp "$forks/gpui-component/locales/ui.yml" "$kit/crates/component/locales/"

patches=()
for fork in gpui gpui_renderer_wgpu gpui_platform_linux cosmic-text harfrust \
  accesskit_atspi_common; do
  patches+=(--config "patch.crates-io.$fork.path=\"$forks/$fork\"")
done
toolchain=$(python3 -c '
import sys, tomllib
with open(sys.argv[1], "rb") as file:
    print(tomllib.load(file)["toolchain"]["channel"])
' "$client/rust-toolchain.toml")

# The whole set runs, since the assertion on unnamed icon-only buttons reaches every test that
# draws one. `a_press_on_the_bar_itself_still_moves_the_window` expects the panic of a test window
# that cannot be moved, which the `gpui` fork's window can, so it is skipped.
cd "$kit"
RUSTUP_TOOLCHAIN=$toolchain cargo "${patches[@]}" test -p gpui-component --features test-support \
  --lib -- --skip a_press_on_the_bar_itself_still_moves_the_window "$@"
