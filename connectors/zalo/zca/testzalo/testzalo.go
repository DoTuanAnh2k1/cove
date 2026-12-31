// Package testzalo lets the tests of the connector use the library's own pretend Zalo. It is not
// part of the original library.
package testzalo

import "github.com/panoti/zca-go/internal/fakezalo"

type (
	Server = fakezalo.Server
	Conn   = fakezalo.Conn
	Frame  = fakezalo.Frame
)

const (
	UID           = fakezalo.UID
	SessionCookie = fakezalo.SessionCookie
)

var (
	New       = fakezalo.New
	LoginData = fakezalo.LoginData
	WriteJSON  = fakezalo.WriteJSON
	WriteLogin = fakezalo.WriteLogin
)
