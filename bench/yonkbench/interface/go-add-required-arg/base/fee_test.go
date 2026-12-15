package bench

import "testing"

func TestFee(t *testing.T) {
	if got := Fee(1000); got != 30 {
		t.Fatalf("Fee(1000) = %d", got)
	}
}
