package ssaalias

func Constant() int {
	total := 4
	ref := &total
	copy := *ref
	copy = amount()
	return copy
}
func Used() int {
	total := amount()
	ref := &total
	copy := *ref
	copy = amount()
	return total + copy
}
func AliasBefore(use func(*int)) int {
	total := amount()
	ref := &total
	use(ref)
	copy := *ref
	copy = amount()
	return copy
}
func Discarded() int {
	total := amount()
	ref := &total
	copy := *ref
	total = amount()
	copy = amount()
	return total + copy
}
func Maybe(update bool) int {
	amount1, amount2 := amount(), amount()
	ref := &amount1
	if update {
		ref = &amount2
	}
	*ref = amount()
	return amount1 + amount2
}
