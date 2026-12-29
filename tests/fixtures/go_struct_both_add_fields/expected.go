package server

import "time"

// Config holds the server settings.
type Config struct {
	// Addr is the listen address.
	Addr string `json:"addr" yaml:"addr"`
	Timeout time.Duration `json:"timeout"` // per request
	// TLS enables HTTPS.
	TLS bool `json:"tls"`
	MaxConns int `json:"max_conns"` // 0 means no limit
}

func (c Config) Listen() string {
	return c.Addr
}
