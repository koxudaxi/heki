# The README's terminal demo: `heki check` follows an `async def` through two helpers to a
# blocking call (EFF101). `scripts/record_demo.sh` runs this tape, puts `heki` on PATH, and
# optimizes the GIF. The project is built here, in a new temporary directory.
Output docs/assets/heki-check.gif

Set Shell "bash"
Set Width 906
Set Height 390
Set FontSize 13
Set Padding 18
Set Framerate 12
Set TypingSpeed 35ms
Set WindowBar Colorful
Set BorderRadius 8
Set Margin 0
Set Theme { "name": "heki", "black": "#3b4a50", "red": "#f47174", "green": "#7fd18b", "yellow": "#f2c45a", "blue": "#5aa9e6", "magenta": "#c792ea", "cyan": "#5fd8c8", "white": "#d6e1e4", "brightBlack": "#6c7f86", "brightRed": "#ff9496", "brightGreen": "#a5e6ae", "brightYellow": "#ffd97a", "brightBlue": "#7cc0ff", "brightMagenta": "#ddb3f5", "brightCyan": "#91ede1", "brightWhite": "#ffffff", "background": "#172328", "foreground": "#d6e1e4", "selection": "#22323a", "cursor": "#d6e1e4" }

# The setup is not recorded.
Hide
Type@1ms `export PS1='$ '` Enter
Type@1ms `cd "$(mktemp -d)" && mkdir app && printf '[project]\nname = "demo"\n' > pyproject.toml` Enter
Type@1ms "cat > app/api.py <<'EOF'" Enter
Type@1ms "from app.users import load_user" Enter
Type@1ms "" Enter
Type@1ms "" Enter
Type@1ms "async def handler(user_id: int) -> dict:" Enter
Type@1ms "    return load_user(user_id)" Enter
Type@1ms "EOF" Enter
Type@1ms "cat > app/users.py <<'EOF'" Enter
Type@1ms "import requests" Enter
Type@1ms "" Enter
Type@1ms "" Enter
Type@1ms "def load_user(user_id: int) -> dict:" Enter
Type@1ms `    return fetch_json(f"https://example.com/users/{user_id}")` Enter
Type@1ms "" Enter
Type@1ms "" Enter
Type@1ms "def fetch_json(url: str) -> dict:" Enter
Type@1ms "    return requests.get(url, timeout=5).json()" Enter
Type@1ms "EOF" Enter
Type@1ms "clear" Enter
Show

Type "tail -n +1 app/*.py" Enter
Sleep 3s
Ctrl+L
Type "heki check" Enter
# The report holds still so that it can be read.
Sleep 4s
