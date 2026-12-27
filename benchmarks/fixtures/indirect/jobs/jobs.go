package jobs

import "net/http"

type Task func() error
type Queue struct {
	Start Task
	Count func() uint
}

func (q Queue) Stop() error { return nil }
func (q Queue) Size() uint  { return 1 }
func Delayed() Task         { return func() error { return nil } }
func Measure() func() uint  { return func() uint { return 1 } }
func Wrap[T any](f func() T) func() T {
	return f
}

func Fetcher() func() *http.Response {
	return func() *http.Response { return nil }
}
