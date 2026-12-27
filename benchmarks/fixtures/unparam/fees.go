package shipping

import "strings"

func Fee(units int, currency string) int {
	return units * 2
}

func rate(units, multiplier int) int {
	return units * multiplier
}

func normalize(label string) (string, error) {
	return strings.TrimSpace(label), nil
}

func tag(label string) string {
	return strings.ToUpper(label)
}

func stub(unused string) bool { return false }

func visit(id, index int) int { return id * 2 }

func countdown(n, origin int) int {
	if n == 0 {
		return 0
	}
	return n + countdown(n-1, origin)
}
