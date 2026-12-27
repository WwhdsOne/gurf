package queue

func Select(
	values []int,
	minimum int,
) int {
	for _, value := range values { // first valid candidate

		if value > 0 &&
			value >= minimum {
			return value
		}
	}
	return 0

}

func Total(values []int) int {
	sum := 0
	add := func(
		value int,
	) {
		sum += value
	}
	for _, value := range values {
		if value > 0 &&
			value < 100 {
			// A comment separates the guard from the first statement.
			add(value)
		}
	}
	return sum
}

func Fallback() []int {
	return []int{

		1,
		2,
	}
}
