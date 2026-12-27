package store

type Journal struct{}

func Open() bool             { return true }
func (Journal) Flush() error { return nil }
func (Journal) Commit() int  { return 0 }
