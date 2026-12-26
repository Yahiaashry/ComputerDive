# Computerdive Safety & Precision Rules

- Always inspect the current screen (`computerdive_screenshot`) before clicking or typing into an unfamiliar or changed UI state.
- Confirm with the user before executing destructive, irreversible, financial, authentication, or external-communication actions on the desktop.
- Prefer `computerdive_action_batch` (pre-flight validated before step 0 executes) and `post_screenshot=True` to keep desktop loops fast and verified.
- Respect built-in safety guards: if the top-left failsafe triggers (`FailsafeTriggered`), a dangerous hotkey (`Ctrl+Alt+Del`, `Win/Super+L`, `Ctrl+Cmd+Q`, `Alt+F4`) is blocked, or a rate limit is hit, stop immediately and ask the user before resuming.
