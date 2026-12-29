package server

import "fmt"

// Config configures a server.
type Config struct {
	Host string
	Port int
}

// Addr returns host:port.
func (c Config) Addr() string {
	return fmt.Sprintf("%s:%d", c.Host, c.Port)
}
