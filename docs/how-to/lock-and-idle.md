# How to Configure Locking and Idle

Tessera can dim the backlight, lock the session, turn displays off, and suspend
after increasing periods without keyboard, pointer, or touch activity.

## Lock Immediately

Press `Super+L` to lock every output immediately. Before the first
direct-session lock, follow
[How to Install and Verify the Lock Screen](lock-screen.md) for PAM setup,
unlock shortcuts (`Escape`/`Ctrl+U`, timeout clear, retry backoff), recovery,
and avatar configuration.

## Configure Automatic Actions

Run `tessera-settings power`, or open Settings from the Control Center's ⚙
button and select **Power Management**.

1. Choose a profile or duplicate one and give the copy a unique name.
2. Choose the power source to edit. This only changes the editor tab.
3. Adjust the enabled timers and brightness. Choose **Custom…** for exact
   seconds. Leave **Suspend** off for
   uninterrupted background jobs. The display timer starts at confirmed
   lock, including a manual lock.
4. Select **Apply** to save the collection and login profile together.
   **Revert** discards the draft. Restore recommended values for one or
   both sources without deleting other profiles.

## Choose a Session Power Profile

Open Control Center (`Super+S`) and choose **Power profile**. Select a
profile for this login. The check mark follows the desktop confirmation.
The CLI equivalent is `tessera system power-profile energy-saver`.
Use `tessera system --json` to inspect `power_profile` and
`idle_inhibited`. Use `tessera system power-profile recommended` to
return to the shipped work policy if the profile is still present.

With the factory defaults, even a battery-powered laptop keeps running
after the screen turns off. Check the charge before leaving it unattended.
Closing the lid, selecting Sleep or reaching a critical battery threshold
can still trigger host power actions.

See the [configuration reference](../reference/config.md#idle-and-locking)
for TOML, exact seconds, bounds and migration.

## Understand Session Differences

A direct DRM/KMS session owns the physical backlight, displays, and system
sleep transition. A nested Tessera session locks inside its own window but
leaves brightness, display power, and suspend to the outer desktop.

Display power-off and suspend wait until the compositor has confirmed a
secure lock. Input wakes powered-down displays behind that lock; it does not
expose the desktop.

See the [Session Service Commands](../reference/session-services.md) for
direct invocation and daemon options.

For PAM setup, safe first-lock testing, recovery, and avatars, use
[How to Install and Verify the Lock Screen](lock-screen.md).
