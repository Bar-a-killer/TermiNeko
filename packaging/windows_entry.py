"""Entry point for a self-contained Windows desktop executable."""

import os
import traceback
from pathlib import Path

if __name__ == "__main__":
    try:
        from neko_visit.desktop import main

        main()
    except Exception:
        diagnostic_path = os.environ.get("TEMINEKO_STARTUP_ERROR_LOG")
        if diagnostic_path:
            try:
                Path(diagnostic_path).write_text(traceback.format_exc(), encoding="utf-8")
            except OSError:
                pass
        raise
