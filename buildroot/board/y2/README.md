# The player's user

With `production-overlay/etc/y2linux/player-user` in the image the player runs as user 991, not as root.
To go back, remove that one file and build again: the player is root as before, and nothing else has to be undone.
`tools/production/validate.py` refuses an image with the file that could not start the player or its apps so.
