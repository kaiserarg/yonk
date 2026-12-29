package tsdb

import "testing"

func TestOpen(t *testing.T) {
	db := open(t)
	db.Close()
}

func TestStaleBlockNotMerged(t *testing.T) {
	db := open(t)
	db.Compact()
	check(t, db, 700)
}

func TestRetention(t *testing.T) {
	db := open(t)
	db.Retain(10)
}

func TestStaleBlockNotMerged(t *testing.T) {
	db := open(t)
	db.DisableCompactions()
	db.Compact()
	check(t, db, 700)
}
