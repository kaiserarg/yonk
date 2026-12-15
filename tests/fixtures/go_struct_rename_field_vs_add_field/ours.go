package server

import "time"

// Config holds the server settings.
type Config struct {
	// Addr is the listen address.
	Addr string `json:"addr" yaml:"addr"`
	ReadTimeout time.Duration `json:"timeout"` // per request
}

func (c Config) Listen() string {
	return c.Addr
}
