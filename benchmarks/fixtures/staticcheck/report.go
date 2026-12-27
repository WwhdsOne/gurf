package sample

import (
	c "context"
	"fmt"
)

func Report(ctx c.Context, labels Labels, meta Outer, ok bool) {
	for k, v := range labels {
		ctx = c.WithValue(ctx, k, v)
	}
	ctx = c.WithValue(ctx, Label("safe"), true)
	if ok == true {
	}
	fmt.Printf(Former())
	fmt.Printf("result: " + Current())
	fmt.Println(ctx, meta.Inner.Value)
}
