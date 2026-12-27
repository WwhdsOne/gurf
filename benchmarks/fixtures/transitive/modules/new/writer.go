package journal

type Writer struct{}

func (Writer) Flush() error { return nil }
func (Writer) Pending() int { return 0 }
