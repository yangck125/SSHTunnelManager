package web

import "embed"

//go:embed index.html styles.css app.js app-icon.png
var Assets embed.FS
