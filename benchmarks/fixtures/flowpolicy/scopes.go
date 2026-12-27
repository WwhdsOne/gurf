package flowpolicy

import (
	"context"
	"net/http"
	"strconv"
	"time"
)

func reread(s string) int16 {
	n, _ := strconv.Atoi(s)
	n, _ = strconv.Atoi(s)
	return int16(n)
}
func nested(s string) int16 {
	n, _ := strconv.Atoi(s)
	if n < 0 {
		n := 1
		_ = int16(n)
	}
	return int16(n)
}
func inherited(ctx context.Context) {
	go func() {
		go work(context.Background())
	}()
}
func fromRequest(r *http.Request) {
	ctx := r.Context()
	go work(context.TODO())
	work(ctx)
}
func callLater(ctx context.Context) {
	_, cancel := context.WithCancel(ctx)
	later := cancel
	defer later()
}
func beforeSleep(ctx context.Context) {
	for {
		work(ctx)
		time.Sleep(time.Second)
	}
}
func uncalled(ctx context.Context) {
	_, cancel := context.WithCancel(ctx)
	_ = cancel
}
func ignored(ctx context.Context) {
	_, _ = context.WithTimeout(ctx, time.Second) // #nosec G118
}
func writeCookie() *http.Cookie {
	cookie := &http.Cookie{Name: "sample", HttpOnly: true, SameSite: http.SameSiteLaxMode}
	{
		cookie := &http.Cookie{}
		cookie.Secure = true
	}
	return cookie
}
