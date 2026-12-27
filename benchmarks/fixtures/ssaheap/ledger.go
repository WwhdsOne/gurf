package ssaheap

func amount() int { return 42 }

type Record struct {
	Credit int
	Debit  int
	Active *int
}

func ByReference() int {
	balance := amount()
	ptr := &balance
	owner := &ptr
	**owner = amount()
	return balance
}

func CopyOfPointer() int {
	balance := amount()
	ptr := &balance
	owner := &ptr
	copy := *owner
	*copy = amount()
	return balance
}

func Redirect() int {
	credit := amount()
	debit := amount()
	ptr := &credit
	saved := ptr
	ptr = &debit
	*ptr = amount()
	return *saved - *ptr
}

func RedirectThroughPointer() int {
	credit := amount()
	debit := amount()
	ptr := &credit
	owner := &ptr
	*owner = &debit
	**owner = amount()
	return credit - debit
}

func SameTarget(ok bool) int {
	balance := amount()
	var ptr *int
	if ok {
		ptr = &balance
	} else {
		ptr = &balance
	}
	*ptr = amount()
	return balance
}

func SelectedTarget(ok bool) int {
	credit := amount()
	debit := amount()
	ptr := &credit
	if ok {
		ptr = &debit
	}
	*ptr = amount()
	return credit - debit
}

func SelectedField() int {
	row := new(Record)
	row.Credit = amount()
	row.Debit = amount()
	ptr := &row.Credit
	saved := ptr
	ptr = &row.Debit
	*ptr = amount()
	return *saved - *ptr
}

func StoredPointer() int {
	balance := amount()
	row := new(Record)
	row.Active = &balance
	*row.Active = amount()
	return balance
}

func Escaped(write func(**int)) int {
	balance := amount()
	ptr := &balance
	owner := &ptr
	write(owner)
	**owner = amount()
	return balance
}

func DeadCopy() int {
	balance := amount()
	ptr := &balance
	owner := &ptr
	tmp := **owner
	tmp = amount()
	return tmp
}
