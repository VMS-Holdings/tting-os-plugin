# Changelog

Now part of tting-os (the Explorer tab). The app no longer installs this plugin or turns it on, and brings the folders
made with it over once. The plugin description now says so. No new version.

## 0.1.2

- Talks to the tting-os shell over a MessagePort the shell hands over after `ready`, so WebKit cannot misattribute the view's messages. Older tting-os versions keep working over window messages.

## 0.1.1

- Drop files from Finder on the view: each file becomes a task in the open folder, with its path (in the plugin data folder) as the body. Needs tting-os with file drops for plugin views.
- Dragging a task out of the view can drop it on a status tab of the task screen.
- Follows the app theme without reloading the view.

## 0.1.0

- First version: a `Folders` view in the task screen (`tasks.view` slot). Folders, folder kinds (five presets, the default folder and your own kinds with an emoji), task links and icon cells live in the plugin's own SQLite file. Drag to move, right-click menu, a path bar, an archive (drop = Done, restore = To do) and a status bar for each folder. Project folders follow the projects in Settings and stay at the top.
