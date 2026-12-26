macro_rules! variant {
    () => {
        "fragment V on ProductVariant {
  id sku price inventoryPolicy inventoryQuantity inventoryItem { tracked }
}"
    };
}

macro_rules! product {
    () => {
        concat!(
            "fragment P on Product {
  id status
  variants(first: 100) { pageInfo { hasNextPage endCursor } nodes { ...V } }
}
",
            variant!()
        )
    };
}

macro_rules! line {
    () => {
        "fragment L on LineItem {
  id title variantTitle sku quantity currentQuantity unfulfilledQuantity
  product { id }
  variant { id }
  originalTotalSet { shopMoney { amount } }
  discountAllocations { allocatedAmountSet { shopMoney { amount } } }
}"
    };
}

macro_rules! shipment {
    () => {
        "fragment S on Fulfillment { id status trackingInfo(first: 10) { company number } }"
    };
}

pub const ABOUT: &str = "query About {
  shop { name currencyCode }
  currentAppInstallation { accessScopes { handle } }
}";

pub const FIND: &str = concat!(
    "query Find($by: ProductIdentifierInput!) {
  product: productByIdentifier(identifier: $by) { ...P }
}
",
    product!()
);

pub const READ: &str = concat!(
    "query Read($id: ID!) { product(id: $id) { ...P } }
",
    product!()
);

pub const VARIANTS: &str = concat!(
    "query Variants($id: ID!, $after: String) {
  product(id: $id) {
    variants(first: 100, after: $after) { pageInfo { hasNextPage endCursor } nodes { ...V } }
  }
}
",
    variant!()
);

pub const DEFINE: &str = "mutation Define($definition: MetafieldDefinitionInput!) {
  metafieldDefinitionCreate(definition: $definition) { userErrors { message code } }
}";

pub const UPLOADS: &str = "mutation Uploads($input: [StagedUploadInput!]!) {
  stagedUploadsCreate(input: $input) {
    stagedTargets { url resourceUrl parameters { name value } }
    userErrors { message }
  }
}";

pub const MAKE: &str = concat!(
    "mutation Make($by: ProductSetIdentifiers!, $input: ProductSetInput!) {
  productSet(synchronous: true, identifier: $by, input: $input) {
    product { ...P }
    userErrors { message }
  }
}
",
    product!()
);

pub const PUBLICATIONS: &str = "query Publications {
  publications(first: 50, catalogType: APP) {
    nodes { id supportsFuturePublishing catalog { title } }
  }
}";

pub const PUBLISH: &str = "mutation Publish($id: ID!, $input: [PublicationInput!]!) {
  publishablePublish(id: $id, input: $input) { userErrors { message } }
}";

pub const STATUS: &str = "mutation Status($product: ProductUpdateInput!) {
  productUpdate(product: $product) { userErrors { message } }
}";

pub const CHANGE: &str = "mutation Change($id: ID!, $variants: [ProductVariantsBulkInput!]!) {
  productVariantsBulkUpdate(productId: $id, variants: $variants) { userErrors { message } }
}";

pub const STOCK: &str = "query Stock($ids: [ID!]!) {
  nodes(ids: $ids) {
    ... on ProductVariant {
      inventoryItem {
        id
        inventoryLevels(first: 20) {
          pageInfo { hasNextPage endCursor }
          nodes { location { id } quantities(names: [\"available\"]) { quantity } }
        }
      }
    }
  }
}";

pub const LEVELS: &str = "query Levels($id: ID!, $after: String) {
  inventoryItem(id: $id) {
    inventoryLevels(first: 50, after: $after) {
      pageInfo { hasNextPage endCursor }
      nodes { location { id } quantities(names: [\"available\"]) { quantity } }
    }
  }
}";

pub const EMPTY: &str = "mutation Empty($input: InventorySetQuantitiesInput!, $key: String!) {
  inventorySetQuantities(input: $input) @idempotent(key: $key) { userErrors { message } }
}";

pub const ORDERS: &str = concat!(
    "query Orders($first: Int!, $inner: Int!, $after: String, $query: String!) {
  orders(first: $first, after: $after, sortKey: UPDATED_AT, query: $query) {
    pageInfo { hasNextPage }
    edges {
      cursor
      node {
        id name createdAt updatedAt cancelledAt displayFinancialStatus currencyCode note email phone
        customer {
          id firstName lastName
          defaultEmailAddress { emailAddress }
          defaultPhoneNumber { phoneNumber }
        }
        billingAddress { firstName lastName name phone }
        shippingAddress {
          firstName lastName name phone company
          address1 address2 city province country countryCodeV2 zip
        }
        lineItems(first: $inner) { pageInfo { hasNextPage endCursor } nodes { ...L } }
        fulfillments(first: 5) {
          ...S
          fulfillmentLineItems(first: $inner) { nodes { quantity lineItem { id } } }
        }
      }
    }
  }
}
",
    line!(),
    "
",
    shipment!()
);

pub const LINES: &str = concat!(
    "query Lines($id: ID!, $after: String) {
  order(id: $id) {
    lineItems(first: 50, after: $after) { pageInfo { hasNextPage endCursor } nodes { ...L } }
  }
}
",
    line!()
);

pub const SHIPMENTS: &str = concat!(
    "query Shipments($id: ID!) {
  order(id: $id) {
    fulfillments(first: 100) {
      ...S
      fulfillmentLineItems(first: 10) {
        pageInfo { hasNextPage endCursor }
        nodes { quantity lineItem { id } }
      }
    }
  }
}
",
    shipment!()
);

pub const SHIPPED: &str = "query Shipped($id: ID!, $after: String) {
  node(id: $id) {
    ... on Fulfillment {
      fulfillmentLineItems(first: 100, after: $after) {
        pageInfo { hasNextPage endCursor }
        nodes { quantity lineItem { id } }
      }
    }
  }
}";

pub const OPEN: &str = "query Open($id: ID!, $after: String) {
  order(id: $id) {
    fulfillmentOrders(first: 10, after: $after) {
      pageInfo { hasNextPage endCursor }
      nodes {
        id status
        assignedLocation { location { id } }
        lineItems(first: 20) {
          pageInfo { hasNextPage endCursor }
          nodes { id remainingQuantity lineItem { id } }
        }
      }
    }
  }
}";

pub const OPEN_LINES: &str = "query OpenLines($id: ID!, $after: String) {
  fulfillmentOrder(id: $id) {
    lineItems(first: 100, after: $after) {
      pageInfo { hasNextPage endCursor }
      nodes { id remainingQuantity lineItem { id } }
    }
  }
}";

pub const FULFILL: &str = "mutation Fulfill($fulfillment: FulfillmentInput!) {
  fulfillmentCreate(fulfillment: $fulfillment) { userErrors { message } }
}";
