package options

type Counter struct {
	Visible int
	written int
	read    int
}

func (c *Counter) Add(n, offset int, _ string) (total int) {
	c.written = n
	ticks := 0
	ticks++
	return c.read + n
}

func Show(unused string, values []int) {
	for i, item := range values {
		_ = i
		item++
	}
	if len(values) > 0 {
		unused := values[0]
		println(unused)
	}
}

func Count(start int, names ...string) func() int {
	return func() int { return start }
}

func Ignore(next func() error) {
	err := next()
	defer func() { println(err) }()
	err = next()
}
