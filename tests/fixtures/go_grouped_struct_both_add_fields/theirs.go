package server

import "time"

type (
	// ID names a server.
	ID string

	// Config holds the server settings.
	Config struct {
		// Addr is the listen address.
		Addr    string        `json:"addr"`
		Timeout time.Duration `json:"timeout"` // per request
		MaxConns int `json:"max_conns"`
	}

	// Store keeps sessions.
	Store interface {
		Get(id ID) (string, error)
		Delete(id ID) error
	}
)

func (c Config) Listen() string {
	return c.Addr
}
