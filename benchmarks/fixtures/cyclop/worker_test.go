package rates

import "testing"

func TestClamp(t *testing.T) {
	if Clamp(-1) != 0 || Clamp(200) != 100 {
		t.Fatal("unexpected bounds")
	}
}
