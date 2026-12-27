package collect

func Duplicate(in []int) []int {
	var out []int
	for _, x := range in {
		out = append(out, x, x)
	}
	return out
}

func Steps(n int) []int {
	steps := []int{}
	for i := 0; i < n; i++ {
		steps = append(steps, i)
	}
	return steps
}

func Merge(left, right []string) []string {
	result := make([]string, 0)
	result = append(result, left...)
	result = append(result, right...)
	return result
}

func Positive(in []int) []int {
	var out []int
	for _, x := range in {
		if x > 0 {
			out = append(out, x)
		}
	}
	return out
}

func Seed(in []int) []int {
	out := make([]int, 0, len(in)+1)
	out = append(out, 0)
	return append(out, in...)
}
