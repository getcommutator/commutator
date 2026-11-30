-- NOT part of the build. This is the one-time recipe that captured the
-- committed DS_Store (the DMG window's layout): mount a UDRW of the staged
-- folder under the name "Commutator", run this against it, unmount, then
-- take the volume's .DS_Store, patch its bwsp WindowBounds to
-- "{{390, 180}, {660, 400}}" (Finder cascades windows around and saves a
-- drifted position), and commit it as dist/macos/dmg/DS_Store. To redo a
-- capture, see the git history of this file for the packaging flow that
-- once used it.
--
-- The traps learned the hard way, for whoever redoes this:
-- - a window that opens maximized ignores the height in `set bounds`;
--   `set zoomed of container window to false` first;
-- - the frame Finder saves is the one on screen at detach, and Sequoia's
--   window cascade moves it out from under you — hence the bounds patch;
-- - the background file reference only resolves on a /Volumes mount of a
--   volume named exactly "Commutator" (the name is inside the bookmark).

on run argv
	set volName to item 1 of argv

	tell application "Finder"
		tell disk volName
			open
			set zoomed of container window to false
			set current view of container window to icon view
			set toolbar visible of container window to false
			set statusbar visible of container window to false
			set pathbar visible of container window to false
			set theViewOptions to the icon view options of container window
			set arrangement of theViewOptions to not arranged
			set shows item info of theViewOptions to false
			set icon size of theViewOptions to 100
			set background picture of theViewOptions to file ".background:background.png"
			set position of item "Commutator.app" of container window to {170, 190}
			set position of item "Applications" of container window to {490, 190}
			-- Park the hidden system entries far offscreen in case they ever show.
			try
				set position of item ".background" of container window to {1300, 64}
				set position of item ".fseventsd" of container window to {1300, 150}
			end try
			close
			open
			delay 1
			set zoomed of container window to false
			set the bounds of container window to {390, 180, 1050, 580}
			set current view of container window to icon view
			set toolbar visible of container window to false
			update without registering applications
			delay 2
		end tell
	end tell
end run
