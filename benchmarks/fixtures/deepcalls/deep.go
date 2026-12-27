package deepcalls

import "net/http"

type Retry struct{}

func (r Retry) Next() Retry            { return r }
func (Retry) Save() error              { return nil }
func (Retry) Count() uint              { return 0 }
func (Retry) Response() *http.Response { return nil }
func Keep[T any](x T) T                { return x }

func Commit(r Retry, err error, done bool) {
	r.Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Save()
	r.Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Count()
	((((((((((((((((((r.Next()).Next()).Next()).Next()).Next()).Next()).Next()).Next()).Next()).Next()).Next()).Next()).Next()).Next()).Next()).Next()).Next()).Next()).Save()
	Keep(Keep(Keep(Keep(Keep(Keep(Keep(Keep(Keep(Keep(Keep(Keep(Keep(err)))))))))))))
	Keep(Keep(Keep(Keep(Keep(Keep(Keep(Keep(Keep(Keep(Keep(Keep(Keep(done)))))))))))))
}

func Nested(save func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() error, count func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() func() uint) uint {
	save()()()()()()()()()()()()()()()()()()()()()()()()()()
	count()()()()()()()()()()()()()()()()()()()()()()()()()()
	return uint(count()()()()()()()()()()()()()()()()()()()()()()()()()())
}

func Current(r Retry) uint {
	return uint(r.Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Count())
}

func Peek(r Retry) int {
	resp := r.Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Response()
	return resp.StatusCode
}

func Checked(r Retry) int {
	resp := r.Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Next().Next().Next().Next().Next().Next().Next().Next().
		Next().Next().Response()
	defer resp.Body.Close()
	return resp.StatusCode
}
