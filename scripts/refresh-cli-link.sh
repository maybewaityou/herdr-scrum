#!/bin/sh
# Point an existing ~/.local/bin/herdr-scrum link at the build in this checkout.
#
# Herdr runs this on every install and update (see [[build]] in the manifest).
# Each one lands in a new directory, and Herdr deletes the old directory later,
# so a link made once would go stale and then break. Nothing happens unless the
# link already leads to another installation of this same plugin.

# <plugin>/<install>/checkout/scripts/refresh-cli-link.sh
checkout=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd) || exit 0
plugin=$(basename -- "$(dirname -- "$(dirname -- "$checkout")")")
link=$HOME/.local/bin/herdr-scrum

case "$(readlink "$link" 2>/dev/null)" in
  */"$plugin"/*/checkout/target/release/herdr-scrum)
    ln -sfn "$checkout/target/release/herdr-scrum" "$link" ||
      echo "could not update $link" >&2
    ;;
esac

# A failing build step aborts the whole install; a stale link must not do that.
exit 0
