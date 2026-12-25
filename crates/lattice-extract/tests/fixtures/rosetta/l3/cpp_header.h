#pragma once
#include <string>
#include <vector>

namespace ledger {
template <typename T>
class Box {
public:
    std::vector<T> items;
    explicit Box(std::vector<T> xs) : items(std::move(xs)) {}
};
}
