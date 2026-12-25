"""`python3 scripts/agent_eval COMMAND`"""

import sys
from pathlib import Path

# Python puts this folder on the path when it is run by its name. Its modules are a package.
sys.path[0] = str(Path(__file__).resolve().parent.parent)

from agent_eval.cli import main  # noqa: E402

if __name__ == "__main__":
    sys.exit(main())
