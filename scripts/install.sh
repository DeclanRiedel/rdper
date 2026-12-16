#!/bin/sh
set -eu
package_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
prefix=${1:-"$HOME/.local"}
install -Dm755 "$package_dir/bin/rdper" "$prefix/bin/rdper"
install -Dm644 "$package_dir/share/icons/hicolor/scalable/apps/rdper.svg" "$prefix/share/icons/hicolor/scalable/apps/rdper.svg"
mkdir -p "$prefix/share/applications" "$prefix/share/doc/rdper"
cp -R "$package_dir/share/doc/rdper/." "$prefix/share/doc/rdper/"
# Desktop activation must work even when the local bin directory is not on PATH.
python3 - "$package_dir/share/applications/rdper.desktop" "$prefix" <<'PY'
from pathlib import Path
import sys
source, prefix = Path(sys.argv[1]), Path(sys.argv[2]).resolve()
binary = str(prefix / "bin/rdper")
escaped = binary.replace('\\', '\\\\').replace('"', '\\"').replace('`', '\\`').replace('$', '\\$').replace('%', '%%')
text = source.read_text().replace('Exec=rdper', f'Exec="{escaped}"').replace('TryExec=rdper', f'TryExec={binary}')
(prefix / 'share/applications/rdper.desktop').write_text(text)
PY
printf 'Installed rdper in %s\n' "$prefix"
