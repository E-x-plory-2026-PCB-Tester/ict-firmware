#!/usr/bin/env python3
"""Run ICT-SCAN PRO with the ict-sim virtual port added to its port menu (used by `just app`).

    ictscan-with-sim.py <path/to/testuj_plytke.py> <port>

pyserial's Linux port enumeration never lists PTYs, so the app cannot otherwise select the
socat port of `just sim`. This wraps `serial.tools.list_ports.comports` and then runs the app
unchanged.
"""

import runpy
import sys
from pathlib import Path


def main() -> None:
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    app = Path(sys.argv[1]).resolve()
    port = sys.argv[2]
    if not app.is_file():
        sys.exit(f"ICT-SCAN PRO not found at {app} (set ICT_APP_DIR)")
    if not Path(port).exists():
        print(f"warning: {port} does not exist yet; start `just sim` first", file=sys.stderr)

    from serial.tools import list_ports, list_ports_common

    real_comports = list_ports.comports

    def comports(*args, **kwargs):
        sim = list_ports_common.ListPortInfo(port, skip_link_detection=True)
        sim.description = "ict-sim (virtual)"
        return [sim, *real_comports(*args, **kwargs)]

    list_ports.comports = comports
    sys.argv = [str(app)]
    sys.path.insert(0, str(app.parent))
    runpy.run_path(str(app), run_name="__main__")


if __name__ == "__main__":
    main()
