package server

import (
	"log"
	"time"
)

// Config holds the server settings.
type Config struct {
	*Logger
	// Addr is the listen address.
	Addr string `json:"addr,omitempty" yaml:"addr"`
	Timeout time.Duration `json:"timeout" yaml:"timeout"` // per request, 0 means none
}

type Logger = log.Logger

func (c Config) Listen() string {
	return c.Addr
}
