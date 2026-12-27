package deepoperands

type Record struct {
	Next  *Record
	Count uint
	Err   error
}

func (r *Record) Result() error { return r.Err }

func first[T any](v T, _ ...T) T { return v }

// A generated call can refer to the same long selector chain many times.
func Report(head *Record) uint {
	a := head.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next
	b := a.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next
	c := b.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next
	d := c.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next
	n := d.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next.Next
	w := first(
		n, n, n, n, n, n, n, n, n, n, n, n, n, n, n, n,
		n, n, n, n, n, n, n, n, n, n, n, n, n, n, n, n,
		n, n, n, n, n, n, n, n, n, n, n, n, n, n, n, n,
		n, n, n, n, n, n, n, n, n, n, n, n, n, n, n, n,
		n, n, n, n, n, n, n, n, n, n, n, n, n, n, n, n,
		n, n, n, n, n, n, n, n, n, n, n, n, n, n, n, n,
	)
	w.Result()
	if err := w.Result(); err != nil {
		return 0
	}
	return uint(w.Count)
}
