package app

import (
	"context"
	"fmt"
	old "io/ioutil"
	"os"
	"os/signal"
	r "reflect"

	api "example.com/vet/lib"
)

//go:fix inline
func plusOne(i int) int { return i + 1 }

func use(msg string) {
	_ = r.Ptr
	_ = r.PtrTo
	_ = r.PtrTo(r.TypeOf(3))
	_, _ = old.ReadFile("x")
	_ = api.Old
	var n api.Previous
	_ = plusOne(api.Inc(int(n)))
	_, _ = context.WithCancel(context.Background())
	ch := make(chan os.Signal)
	signal.Notify(ch)
	fmt.Printf(msg)
}

func shadow(r struct{ Ptr int }) int { return r.Ptr }
