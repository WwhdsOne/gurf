package logpolicy

import (
	"fmt"
	out "log"
	s "log/slog"
	u "net/url"
	"os"
	q "strconv"
)

func Basic() {
	v := os.Getenv("DEMO_LINE")
	text := fmt.Sprintf("label=%s", v)
	out.Print(text)
	out.Printf("%s %s", v, v)
	s.Debug(v, "example", v)
	s.Error("test", "value", text)
	clean := q.Quote(v)
	out.Println(clean)
	out.Println(u.QueryEscape(v))
	out.Println(os.Getenv("DEMO_LINE"))
	out.Println("label", v) // #nosec G706
}
func Overwrite(x bool) {
	raw := "sample"
	if x {
		raw = os.Getenv("DEMO_LINE")
		s.Info(raw)
	} else {
		s.Info(raw)
	}
	s.Info(raw)
	raw = "reset"
	out.Print(raw)
}
func Aliases(flag bool) {
	a, b := os.Getenv("DEMO_LINE"), "placeholder"
	if flag {
		a, b = b, a
	}
	out.Print(a)
	out.Print(b)
}
