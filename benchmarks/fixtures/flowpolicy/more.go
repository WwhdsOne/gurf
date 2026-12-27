package flowpolicy

import (
	"context"
	"net/http"
	"strconv"
	"time"
)

func assignedNumber(s string) int16 {
	var n int
	n, _ = strconv.Atoi(s)
	return int16(n)
}
func declaredNumber(s string) int16 {
	var n, _ = strconv.Atoi(s)
	return int16(n)
}
func restart(ctx context.Context) {
	ctx, cancel := context.WithCancel(ctx)
	cancel()
	ctx, cancel = context.WithDeadline(ctx, time.Time{})
	_ = ctx
}
func outer(ctx context.Context) {
	bg := context.TODO()
	go work(bg)
	go detached()
}
func detached() { work(context.Background()) }
func independent() {
	go work(context.Background())
	context.WithCancel(context.Background())
}
func viaRequest(w *http.Request) {
	go work(context.TODO())
}
func timed(ctx context.Context) {
	for {
		time.Sleep(time.Second)
		time.Sleep(time.Minute)
	}
}
func breaks(ctx context.Context) {
	for {
		time.Sleep(time.Second)
		if ctx.Err() != nil {
			break
		}
	}
}
func configured() *http.Cookie {
	v := &http.Cookie{Name: "v"}
	v.Secure = true
	v.HttpOnly = true
	v.SameSite = http.SameSiteStrictMode
	return v
}
func cookieVar() *http.Cookie {
	var v http.Cookie
	v.Name = "v"
	return &v
}
func empty() *http.Cookie { return &http.Cookie{} }
func forward(ctx context.Context) (context.Context, context.CancelFunc) {
	return context.WithCancel(ctx)
}
func passed(ctx context.Context, use func(context.CancelFunc)) {
	_, cancel := context.WithCancel(ctx)
	use(cancel)
}
