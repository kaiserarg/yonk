package server

import "testing"

func TestAddr(t *testing.T) {
	if (Config{Host: "h", Port: 1}).Addr() != "h:1" {
		t.Fatal("Addr")
	}
}
