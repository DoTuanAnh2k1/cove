module shuttle-zalo

go 1.26.0

toolchain go1.27.5

require (
	github.com/mattn/go-sqlite3 v1.14.55
	github.com/panoti/zca-go v0.0.0
)

replace github.com/panoti/zca-go => ./zca

require (
	github.com/coder/websocket v1.8.17 // indirect
	github.com/klauspost/compress v1.21.0 // indirect
	golang.org/x/crypto v0.62.0 // indirect
	golang.org/x/sys v0.51.0 // indirect
)
