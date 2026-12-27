package store

type Journal struct{}

func Open() error             { return nil }
func (Journal) Flush() int    { return 0 }
func (Journal) Commit() error { return nil }
