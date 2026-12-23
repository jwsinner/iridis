alias Shop.Repo
alias Shop.Store.{Product, Review}

for {name, price, n} <- [
      {"Keyboard", 4900, 3},
      {"Mouse", 1900, 2},
      {"Monitor", 18900, 1},
      {"Desk lamp", 3500, 2},
      {"USB hub", 2500, 0},
      {"Webcam", 6900, 2}
    ] do
  product = Repo.insert!(%Product{name: name, price_cents: price})

  for i <- 1..n//1 do
    Repo.insert!(%Review{product_id: product.id, rating: rem(i + price, 5) + 1, body: "Review #{i} of #{name}"})
  end
end
