package ledger

import (
	old "example.org/legacy/store"
	current "example.org/next/store"
)

func Migrate(a old.Journal, b current.Journal) error {
	old.Open()
	current.Open()
	a.Flush()
	b.Flush()
	_ = a.Commit()
	_ = b.Commit()
	return a.Commit()
}
