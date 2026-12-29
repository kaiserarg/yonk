package tsdb

import "testing"

func TestOpen(t *testing.T) {
	db := open(t)
	db.Close()
}

func TestRetention(t *testing.T) {
	db := open(t)
	db.Retain(10)
}
