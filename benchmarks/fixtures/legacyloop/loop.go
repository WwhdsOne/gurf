package loops

func collect(values []int) []*int {
	var refs []*int
	for _, n := range values {
		refs = append(refs, &n)
	}
	return refs
}

func first(values []int) *int {
	for _, n := range values {
		return &n
	}
	return nil
}

func copyOf(values []int) []*int {
	var refs []*int
	for _, n := range values {
		n := n
		refs = append(refs, &n)
	}
	return refs
}
