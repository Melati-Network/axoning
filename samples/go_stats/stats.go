package main

import "strings"

type Series struct {
	Label string
	Base  int
}

func (s Series) Adjusted(delta int) int {
	return s.Base + delta
}

func SumSlice(vals []int) int {
	total := 0
	for _, v := range vals {
		total += v
	}
	return total
}

func NormalizeLabel(raw string) string {
	return strings.ToUpper(strings.TrimSpace(raw))
}
