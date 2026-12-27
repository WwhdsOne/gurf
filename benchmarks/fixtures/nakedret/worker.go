package values

type Worker struct {
	limit int
}

func (w Worker) Apply(raw int) (n int) {
	clamp := func(v int) (result int) {
		if v > w.limit {
			result = w.limit
			return
		}
		return v
	}
	n = clamp(raw)
	return
}

func Notify(raw int) {
	if raw < 0 {
		return
	}
	println(raw)
}
