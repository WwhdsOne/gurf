package flowpolicy

import (
	c "context"
	h "net/http"
	s "strconv"
	"time"
)

func convert(text string) {
	n, _ := s.Atoi(text)
	_ = int32(n)
	_ = int16(n)
	_ = int8(n)
	if text == "" {
		n := 1
		_ = int32(n)
	}
	_ = int32(n) // #nosec G109
}

func work(c.Context) {}
func task(ctx c.Context) {
	go work(c.Background())
	go work(ctx)
	go func() { work(c.TODO()) }()
}
func drop(parent c.Context) {
	ctx, _ := c.WithCancel(parent)
	work(ctx)
}
func loose(parent c.Context) {
	_, stop := c.WithTimeout(parent, time.Second)
	_ = stop
}
func clean(parent c.Context) {
	child, cancel := c.WithCancel(parent)
	defer cancel()
	work(child)
}
func release(parent c.Context) c.CancelFunc {
	_, cancel := c.WithCancel(parent)
	return cancel
}
func repeat(ctx c.Context) {
	for {
		time.Sleep(time.Second)
	}
}
func finite(ctx c.Context) {
	for i := 0; i < 2; i++ {
		time.Sleep(time.Second)
	}
}
func guarded(ctx c.Context) {
	for {
		select {
		case <-ctx.Done():
			return
		default:
			time.Sleep(time.Second)
		}
	}
}
func sample() *h.Cookie {
	return &h.Cookie{Name: "sample"}
}
func plain() h.Cookie {
	return h.Cookie{Name: "a", Secure: true, HttpOnly: true}
}
func complete() *h.Cookie {
	return &h.Cookie{Name: "b", Secure: true, HttpOnly: true, SameSite: h.SameSiteLaxMode}
}
func assigned() *h.Cookie {
	x := new(h.Cookie)
	x.Name = "a"
	return x
}
